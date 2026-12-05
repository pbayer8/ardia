use std::collections::HashMap;
use std::time::Duration;

use ardia_state::settings::SettingsPatch;
use ardia_state::windows::Popover;
use ardia_state::{Action, TabId};
use gpui::{
    AppContext as _, Bounds, Hsla, Modifiers, MouseButton, Pixels, Point, Quad, TestAppContext,
    VisualTestContext, point, px, size,
};

use super::support::Browser;
use super::support::MacGlass;
use crate::host::UiHost as _;
use crate::host_data::{
    CastDevice, CastDeviceKind, CastDeviceState, CastPanel, ExtensionItem, ExtensionPopupView,
};
use crate::mock::HostCall;
use crate::msg::Msg;
use crate::site::SitePage;
use crate::site::model::BlockedPopupItem;

const FRAME: Duration = Duration::from_micros(16_667);
const BOUNDS_SLOP: f32 = 1.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExpectedSurface {
    None,
    Solid,
    Glass,
}

#[derive(Clone, Debug)]
struct FrameSnapshot {
    frame: usize,
    phase: &'static str,
    selectors: HashMap<&'static str, Bounds<Pixels>>,
    field_fill: Option<Hsla>,
    field_glass_tint: Option<Hsla>,
    button_fill_alpha: f32,
}

#[derive(Clone, Debug)]
struct FlickerSpec {
    name: &'static str,
    field_selector: &'static str,
    watched_selectors: Vec<&'static str>,
    expected_surface: ExpectedSurface,
    button_selector: Option<&'static str>,
}

fn hsla_diff(a: Hsla, b: Hsla) -> f32 {
    let ra = a.to_rgb();
    let rb = b.to_rgb();
    (ra.r - rb.r)
        .abs()
        .max((ra.g - rb.g).abs())
        .max((ra.b - rb.b).abs())
        .max((ra.a - rb.a).abs())
}

fn quad_matches_bounds(quad: &Quad, target: Bounds<Pixels>, scale: f32) -> bool {
    let x = quad.bounds.origin.x.0 / scale;
    let y = quad.bounds.origin.y.0 / scale;
    let w = quad.bounds.size.width.0 / scale;
    let h = quad.bounds.size.height.0 / scale;
    let tx = f32::from(target.origin.x);
    let ty = f32::from(target.origin.y);
    let tw = f32::from(target.size.width);
    let th = f32::from(target.size.height);
    (x - tx).abs() <= 2.0 && (y - ty).abs() <= 2.0 && (w - tw).abs() <= 2.0 && (h - th).abs() <= 2.0
}

fn solid_fill_for(quads: &[Quad], bounds: Bounds<Pixels>, scale: f32) -> Option<Hsla> {
    quads
        .iter()
        .filter(|q| quad_matches_bounds(q, bounds, scale))
        .filter_map(|q| q.background.as_solid())
        .filter(|c| c.a > 0.001)
        .max_by(|a, b| a.a.total_cmp(&b.a))
}

fn snapshot_from_window(
    window: &gpui::Window,
    frame: usize,
    phase: &'static str,
    spec: &FlickerSpec,
) -> FrameSnapshot {
    let scale = window.scale_factor();
    let quads = window.painted_quads();
    let mut selectors = HashMap::new();
    for &sel in &spec.watched_selectors {
        if let Some(bounds) = window.debug_bounds(sel) {
            selectors.insert(sel, bounds);
        }
    }
    let field_bounds = window.debug_bounds(spec.field_selector);
    if let Some(bounds) = field_bounds {
        selectors.insert(spec.field_selector, bounds);
    }
    let button_bounds = spec
        .button_selector
        .and_then(|sel| window.debug_bounds(sel));
    if let (Some(sel), Some(bounds)) = (spec.button_selector, button_bounds) {
        selectors.insert(sel, bounds);
    }
    let field_fill = field_bounds.and_then(|bounds| solid_fill_for(&quads, bounds, scale));
    let field_glass_tint = field_bounds.and_then(|bounds| {
        let tx = f32::from(bounds.origin.x);
        let ty = f32::from(bounds.origin.y);
        let tw = f32::from(bounds.size.width);
        let th = f32::from(bounds.size.height);
        window
            .rendered_scene()
            .liquid_glass_regions
            .iter()
            .filter(|region| {
                let rx = region.bounds.origin.x.0 / scale;
                let ry = region.bounds.origin.y.0 / scale;
                let rw = region.bounds.size.width.0 / scale;
                let rh = region.bounds.size.height.0 / scale;
                (rx - tx).abs() <= 2.0
                    && (ry - ty).abs() <= 2.0
                    && (rw - tw).abs() <= 2.0
                    && (rh - th).abs() <= 2.0
                    && region.alpha > 0.01
            })
            .filter_map(|region| region.tint.map(Hsla::from))
            .max_by(|a, b| a.a.total_cmp(&b.a))
    });
    let button_fill_alpha = button_bounds
        .and_then(|bounds| solid_fill_for(&quads, bounds, scale))
        .map_or(0.0, |c| c.a);
    FrameSnapshot {
        frame,
        phase,
        selectors,
        field_fill,
        field_glass_tint,
        button_fill_alpha,
    }
}

fn capture_single_frame(
    browser: &Browser,
    cx: &mut TestAppContext,
    frame: usize,
    phase: &'static str,
    spec: &FlickerSpec,
) -> FrameSnapshot {
    cx.update_window(browser.handle.into(), |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        snapshot_from_window(window, frame, phase, spec)
    })
    .expect("window is open")
}

fn dispatch_and_capture_first_frame(
    browser: &Browser,
    cx: &mut TestAppContext,
    input: gpui::PlatformInput,
    frame: usize,
    phase: &'static str,
    spec: &FlickerSpec,
) -> FrameSnapshot {
    cx.update_window(browser.handle.into(), |_, window, cx| {
        window.dispatch_event(input, cx);
        window.refresh();
        window.draw(cx).clear(cx);
        snapshot_from_window(window, frame, phase, spec)
    })
    .expect("window is open")
}

fn debug_bounds_now(
    browser: &Browser,
    cx: &mut TestAppContext,
    selector: &'static str,
) -> Option<Bounds<Pixels>> {
    cx.update_window(browser.handle.into(), |_, window, _| {
        window.debug_bounds(selector)
    })
    .expect("window is open")
}

fn check_no_flicker(spec: &FlickerSpec, frames: &[FrameSnapshot]) -> Vec<String> {
    let mut violations = Vec::new();
    let Some(first) = frames.first() else {
        return vec![format!("[{}] no frames captured", spec.name)];
    };

    let checked_selectors = std::iter::once(spec.field_selector).chain(
        spec.watched_selectors
            .iter()
            .copied()
            .filter(|&sel| sel != spec.field_selector),
    );
    for sel in checked_selectors {
        let mut seen_present = false;
        let mut disappeared_at: Option<usize> = None;
        let baseline = first.selectors.get(sel).copied();
        if baseline.is_none() {
            violations.push(format!(
                "[{}] baseline frame 0 ({}) missing watched selector {sel:?}",
                spec.name, first.phase
            ));
        }
        for snap in frames {
            let current = snap.selectors.get(sel).copied();
            match current {
                Some(bounds) => {
                    if let Some(lost_at) = disappeared_at {
                        violations.push(format!(
                            "[{}] selector {sel:?} flickered: disappeared at frame {lost_at}, reappeared at frame {} ({})",
                            spec.name, snap.frame, snap.phase
                        ));
                        disappeared_at = None;
                    }
                    if let Some(base) = baseline {
                        let dx = (f32::from(bounds.origin.x) - f32::from(base.origin.x)).abs();
                        let dy = (f32::from(bounds.origin.y) - f32::from(base.origin.y)).abs();
                        let dw = (f32::from(bounds.size.width) - f32::from(base.size.width)).abs();
                        let dh =
                            (f32::from(bounds.size.height) - f32::from(base.size.height)).abs();
                        if dx > BOUNDS_SLOP
                            || dy > BOUNDS_SLOP
                            || dw > BOUNDS_SLOP
                            || dh > BOUNDS_SLOP
                        {
                            violations.push(format!(
                                "[{}] selector {sel:?} jumped at frame {} ({}): base={base:?}, got={bounds:?}",
                                spec.name, snap.frame, snap.phase
                            ));
                        }
                    }
                    seen_present = true;
                }
                None => {
                    if seen_present && disappeared_at.is_none() {
                        disappeared_at = Some(snap.frame);
                    }
                }
            }
        }
        if let Some(lost_at) = disappeared_at {
            violations.push(format!(
                "[{}] selector {sel:?} vanished at frame {lost_at} and never returned",
                spec.name
            ));
        }
    }

    match spec.expected_surface {
        ExpectedSurface::None => {}
        ExpectedSurface::Solid | ExpectedSurface::Glass => {
            let (kind, read): (&str, fn(&FrameSnapshot) -> Option<Hsla>) =
                match spec.expected_surface {
                    ExpectedSurface::Solid => ("solid fill", |s| s.field_fill),
                    ExpectedSurface::Glass => ("glass tint", |s| s.field_glass_tint),
                    ExpectedSurface::None => unreachable!(),
                };
            match read(first) {
                None => violations.push(format!(
                    "[{}] baseline frame 0 ({}) missing expected {kind} on {:?}",
                    spec.name, first.phase, spec.field_selector
                )),
                Some(base) => {
                    let mut dipped_at: Option<usize> = None;
                    for snap in frames.iter().skip(1) {
                        let surface = read(snap);
                        let matches = surface.is_some_and(|c| hsla_diff(c, base) <= 0.02);
                        if !matches {
                            if dipped_at.is_none() {
                                dipped_at = Some(snap.frame);
                            }
                        } else if let Some(at) = dipped_at {
                            violations.push(format!(
                                "[{}] address field {kind} flickered at frame {at} (recovered at frame {} {}): base={base:?}, dipped={:?}",
                                spec.name,
                                snap.frame,
                                snap.phase,
                                read(&frames[at])
                            ));
                            dipped_at = None;
                        }
                    }
                    if let Some(at) = dipped_at {
                        violations.push(format!(
                            "[{}] address field {kind} dropped at frame {at} ({}) and stayed off: base={base:?}, got={:?}",
                            spec.name,
                            frames[at].phase,
                            read(&frames[at])
                        ));
                    }
                }
            }
        }
    }

    if let Some(btn) = spec.button_selector {
        let base_alpha = first.button_fill_alpha;
        if base_alpha <= 0.01 {
            violations.push(format!(
                "[{}] baseline frame 0 ({}) missing hover fill on button {btn:?} (alpha={base_alpha:.3})",
                spec.name, first.phase
            ));
        } else {
            let mut dipped_at: Option<(usize, f32)> = None;
            for snap in frames.iter().skip(1) {
                if snap.button_fill_alpha < base_alpha * 0.5 {
                    if dipped_at.is_none() {
                        dipped_at = Some((snap.frame, snap.button_fill_alpha));
                    }
                } else if let Some((at, low)) = dipped_at {
                    violations.push(format!(
                        "[{}] hovered button {btn:?} fill dipped at frame {at} ({low:.3} vs base {base_alpha:.3}) and recovered at frame {} ({})",
                        spec.name, snap.frame, snap.phase
                    ));
                    dipped_at = None;
                }
            }
            if let Some((at, low)) = dipped_at {
                violations.push(format!(
                    "[{}] hovered button {btn:?} fill dropped at frame {at} ({low:.3} vs base {base_alpha:.3}) and stayed off",
                    spec.name
                ));
            }
        }
    }

    violations
}

fn setting(
    browser: &Browser,
    cx: &mut TestAppContext,
    key: &str,
    value: impl Into<serde_json::Value>,
) {
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: SettingsPatch::new().set(key, value.into()),
            from_sync: false,
        },
    );
    browser.redraw(cx);
}

fn pinned_extension(id: &str, name: &str, index: u32) -> ExtensionItem {
    ExtensionItem {
        id: id.into(),
        name: name.into(),
        enabled: true,
        pinned: true,
        pinned_index: Some(index),
        has_action: true,
        ..ExtensionItem::default()
    }
}

fn cast_panel(tab: &TabId) -> CastPanel {
    CastPanel {
        tab: Some(tab.clone()),
        dialog_id: 1,
        header: String::new(),
        devices: vec![CastDevice {
            id: "tv".into(),
            name: "Living Room TV".into(),
            kind: CastDeviceKind::Tv,
            state: CastDeviceState::Connected,
            route_id: "route-1".into(),
            modes: 2,
            ..CastDevice::default()
        }],
        permission_rejected: false,
        screen: false,
    }
}

fn advance_and_capture(
    browser: &Browser,
    cx: &mut TestAppContext,
    frames: &mut Vec<FrameSnapshot>,
    phase: &'static str,
    spec: &FlickerSpec,
    count: usize,
) {
    for _ in 0..count {
        let idx = frames.len();
        frames.push(capture_single_frame(browser, cx, idx, phase, spec));
        cx.run_until_parked();
        let idx = frames.len();
        frames.push(capture_single_frame(browser, cx, idx, phase, spec));
        crate::sidebar::motion_clock::advance(FRAME);
        cx.executor().advance_clock(FRAME);
        cx.run_until_parked();
    }
}

fn dispatch_mouse_move(browser: &Browser, cx: &mut TestAppContext, position: Point<Pixels>) {
    cx.update_window(browser.handle.into(), |_, window, cx| {
        window.dispatch_event(
            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                position,
                pressed_button: None,
                modifiers: Modifiers::none(),
            }),
            cx,
        );
    })
    .expect("window is open");
}

fn dispatch_mouse_up(
    browser: &Browser,
    cx: &mut TestAppContext,
    position: Point<Pixels>,
    button: MouseButton,
) {
    cx.update_window(browser.handle.into(), |_, window, cx| {
        window.dispatch_event(
            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                button,
                position,
                modifiers: Modifiers::none(),
                click_count: 1,
            }),
            cx,
        );
    })
    .expect("window is open");
}

struct ToggleClicks {
    hover: Point<Pixels>,
    open: Point<Pixels>,
    close: Point<Pixels>,
    right_click_open: bool,
}

fn drive_hover_open_close_film(
    browser: &Browser,
    cx: &mut TestAppContext,
    spec: &FlickerSpec,
    clicks: ToggleClicks,
    verify_open: impl Fn(&Browser, &mut TestAppContext),
    verify_closed: impl Fn(&Browser, &mut TestAppContext),
) -> Vec<FrameSnapshot> {
    let hover_point = clicks.hover;
    let open_click = clicks.open;
    let close_click = clicks.close;
    let right_click_open = clicks.right_click_open;
    crate::sidebar::motion_clock::step_by_hand();
    dispatch_mouse_move(browser, cx, hover_point);
    cx.run_until_parked();
    for _ in 0..6 {
        crate::sidebar::motion_clock::advance(FRAME);
        cx.executor().advance_clock(FRAME);
        cx.run_until_parked();
        let _ = capture_single_frame(browser, cx, 0, "warmup", spec);
    }
    cx.run_until_parked();

    let mut frames = Vec::new();
    frames.push(capture_single_frame(browser, cx, 0, "hover-steady", spec));

    let button = if right_click_open {
        MouseButton::Right
    } else {
        MouseButton::Left
    };
    dispatch_mouse_move(browser, cx, open_click);
    let idx = frames.len();
    frames.push(dispatch_and_capture_first_frame(
        browser,
        cx,
        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
            button,
            position: open_click,
            modifiers: Modifiers::none(),
            click_count: 1,
            first_mouse: false,
        }),
        idx,
        "open-down",
        spec,
    ));
    cx.run_until_parked();
    let idx = frames.len();
    frames.push(capture_single_frame(
        browser,
        cx,
        idx,
        "open-down-after",
        spec,
    ));
    let idx = frames.len();
    frames.push(dispatch_and_capture_first_frame(
        browser,
        cx,
        gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
            button,
            position: open_click,
            modifiers: Modifiers::none(),
            click_count: 1,
        }),
        idx,
        "open-up",
        spec,
    ));
    cx.run_until_parked();
    advance_and_capture(browser, cx, &mut frames, "open-settle", spec, 8);
    verify_open(browser, cx);

    if close_click != open_click {
        let idx = frames.len();
        frames.push(dispatch_and_capture_first_frame(
            browser,
            cx,
            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                position: close_click,
                pressed_button: None,
                modifiers: Modifiers::none(),
            }),
            idx,
            "move-before-close",
            spec,
        ));
        cx.run_until_parked();
    }

    let idx = frames.len();
    frames.push(dispatch_and_capture_first_frame(
        browser,
        cx,
        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
            button: MouseButton::Left,
            position: close_click,
            modifiers: Modifiers::none(),
            click_count: 1,
            first_mouse: false,
        }),
        idx,
        "close-down-frame-0",
        spec,
    ));
    cx.run_until_parked();
    let idx = frames.len();
    frames.push(capture_single_frame(
        browser,
        cx,
        idx,
        "close-down-frame-1",
        spec,
    ));
    cx.run_until_parked();
    let idx = frames.len();
    frames.push(capture_single_frame(
        browser,
        cx,
        idx,
        "close-down-frame-2",
        spec,
    ));
    let idx = frames.len();
    frames.push(dispatch_and_capture_first_frame(
        browser,
        cx,
        gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
            button: MouseButton::Left,
            position: close_click,
            modifiers: Modifiers::none(),
            click_count: 1,
        }),
        idx,
        "close-up-frame-0",
        spec,
    ));
    cx.run_until_parked();
    advance_and_capture(browser, cx, &mut frames, "close-settle", spec, 8);
    verify_closed(browser, cx);

    crate::sidebar::motion_clock::run_freely();
    frames
}

fn assert_clean_film(spec: &FlickerSpec, frames: &[FrameSnapshot]) {
    let violations = check_no_flicker(spec, frames);
    assert!(
        violations.is_empty(),
        "{} flicker violation(s) for {:?}:\n{}",
        violations.len(),
        spec.name,
        violations.join("\n")
    );
}

fn hover_field_and_find(
    browser: &Browser,
    cx: &mut TestAppContext,
    field: &'static str,
    target: &'static str,
) -> (Point<Pixels>, Point<Pixels>) {
    let field_bounds = browser
        .bounds(cx, field)
        .unwrap_or_else(|| panic!("{field} missing"));
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(field_bounds.center(), None, Modifiers::none());
    visual.run_until_parked();
    browser.redraw(cx);
    let target_bounds = browser
        .bounds(cx, target)
        .unwrap_or_else(|| panic!("{target} missing while hovering {field}"));
    (field_bounds.center(), target_bounds.center())
}

#[gpui::test]
fn sidebar_site_controls_toggle_never_flickers_in_classic_or_glass(cx: &mut TestAppContext) {
    for glass in [false, true] {
        let browser = Browser::open_with(cx, |host| {
            host.set_extensions(vec![pinned_extension("ext-a", "Alpha", 0)]);
        });
        VisualTestContext::from_window(browser.handle.into(), cx).composite_mac_glass(glass);
        crate::look::note_liquid_glass_available(glass);
        setting(&browser, cx, "addressBar", "sidebar");
        setting(&browser, cx, "addressBarButtons", "hover");
        setting(&browser, cx, "showBookmarks", false);
        setting(
            &browser,
            cx,
            "glassTintAmount",
            if glass { 0.5 } else { 0.0 },
        );
        if glass {
            setting(&browser, cx, "appearance", "dark");
        }
        browser.new_tab(cx, "https://x.com/home");
        browser.redraw(cx);

        let (_, btn_center) =
            hover_field_and_find(&browser, cx, "arc-address", "field-site-trailing");
        let spec = FlickerSpec {
            name: if glass {
                "sidebar site controls toggle (glass)"
            } else {
                "sidebar site controls toggle (classic)"
            },
            field_selector: "arc-address",
            watched_selectors: vec![
                "url-trail-shown",
                "field-copy",
                "field-site-trailing",
                "sidebar-field-extensions",
            ],
            expected_surface: if glass {
                ExpectedSurface::Glass
            } else {
                ExpectedSurface::Solid
            },
            button_selector: Some("field-site-trailing"),
        };
        let frames = drive_hover_open_close_film(
            &browser,
            cx,
            &spec,
            ToggleClicks {
                hover: btn_center,
                open: btn_center,
                close: btn_center,
                right_click_open: false,
            },
            |b, _| {
                assert_eq!(
                    b.state()
                        .window(b.window.as_str())
                        .and_then(|w| w.chrome.popover.clone()),
                    Some(Popover::SiteControls)
                );
            },
            |b, _| {
                assert_eq!(
                    b.state()
                        .window(b.window.as_str())
                        .and_then(|w| w.chrome.popover.clone()),
                    None
                );
            },
        );
        assert_clean_film(&spec, &frames);
    }
}

#[gpui::test]
fn sidebar_site_controls_close_from_elsewhere_in_search_bar_never_flickers(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open_with(cx, |host| {
        host.set_extensions(vec![pinned_extension("ext-a", "Alpha", 0)]);
    });
    setting(&browser, cx, "addressBar", "sidebar");
    setting(&browser, cx, "addressBarButtons", "hover");
    setting(&browser, cx, "showBookmarks", false);
    browser.new_tab(cx, "https://x.com/home");
    browser.redraw(cx);

    let (_, site_center) = hover_field_and_find(&browser, cx, "arc-address", "field-site-trailing");
    let copy_center = browser
        .bounds(cx, "field-copy")
        .expect("field-copy visible")
        .center();
    let spec = FlickerSpec {
        name: "sidebar site controls close from copy button area",
        field_selector: "arc-address",
        watched_selectors: vec![
            "url-trail-shown",
            "field-copy",
            "field-site-trailing",
            "sidebar-field-extensions",
        ],
        expected_surface: ExpectedSurface::Solid,
        button_selector: None,
    };
    let frames = drive_hover_open_close_film(
        &browser,
        cx,
        &spec,
        ToggleClicks {
            hover: site_center,
            open: site_center,
            close: copy_center,
            right_click_open: false,
        },
        |b, _| {
            assert_eq!(
                b.state()
                    .window(b.window.as_str())
                    .and_then(|w| w.chrome.popover.clone()),
                Some(Popover::SiteControls)
            );
        },
        |b, _| {
            assert_eq!(
                b.state()
                    .window(b.window.as_str())
                    .and_then(|w| w.chrome.popover.clone()),
                None
            );
        },
    );
    assert_clean_film(&spec, &frames);
}

#[gpui::test]
fn sidebar_extensions_menu_cast_url_menu_and_empty_tab_never_flicker(cx: &mut TestAppContext) {
    let browser = Browser::open_with(cx, |host| {
        host.set_extensions(vec![
            pinned_extension("ext-a", "Alpha", 0),
            pinned_extension("ext-b", "Bravo", 1),
            pinned_extension("ext-c", "Charlie", 2),
            pinned_extension("ext-d", "Delta", 3),
            pinned_extension("ext-e", "Echo", 4),
            pinned_extension("ext-f", "Foxtrot", 5),
        ]);
    });
    setting(&browser, cx, "addressBar", "sidebar");
    setting(&browser, cx, "addressBarButtons", "hover");
    setting(&browser, cx, "showBookmarks", false);
    let tab = browser.new_tab(cx, "https://x.com/home");
    browser.redraw(cx);

    let (field_center, ext_btn) =
        hover_field_and_find(&browser, cx, "arc-address", "toolbar-extensions");
    let field_left = browser
        .bounds(cx, "arc-address")
        .expect("arc-address")
        .origin
        + point(px(16.0), px(16.0));
    let ext_spec = FlickerSpec {
        name: "sidebar extensions overflow menu toggle",
        field_selector: "arc-address",
        watched_selectors: vec![
            "url-trail-shown",
            "field-copy",
            "field-site-trailing",
            "toolbar-extensions",
        ],
        expected_surface: ExpectedSurface::Solid,
        button_selector: None,
    };
    let ext_frames = drive_hover_open_close_film(
        &browser,
        cx,
        &ext_spec,
        ToggleClicks {
            hover: ext_btn,
            open: ext_btn,
            close: field_left,
            right_click_open: false,
        },
        |b, cx| assert!(b.view(cx, |v| v.ui().menu.is_some())),
        |b, cx| assert!(b.view(cx, |v| v.ui().menu.is_none())),
    );
    assert_clean_film(&ext_spec, &ext_frames);

    let menu_spec = FlickerSpec {
        name: "sidebar url context menu open and close",
        field_selector: "arc-address",
        watched_selectors: vec![
            "url-trail-shown",
            "field-copy",
            "field-site-trailing",
            "sidebar-field-extensions",
        ],
        expected_surface: ExpectedSurface::Solid,
        button_selector: None,
    };
    let menu_frames = drive_hover_open_close_film(
        &browser,
        cx,
        &menu_spec,
        ToggleClicks {
            hover: field_center,
            open: field_center,
            close: field_left,
            right_click_open: true,
        },
        |b, cx| assert!(b.view(cx, |v| v.ui().menu.is_some())),
        |b, cx| assert!(b.view(cx, |v| v.ui().menu.is_none())),
    );
    assert_clean_film(&menu_spec, &menu_frames);

    browser
        .host
        .set_cast_panel(tab.clone(), Some(cast_panel(&tab)));
    browser.redraw(cx);
    let (_, cast_btn) = hover_field_and_find(&browser, cx, "arc-address", "toolbar-cast");
    let cast_spec = FlickerSpec {
        name: "sidebar cast popover toggle",
        field_selector: "arc-address",
        watched_selectors: vec![
            "url-trail-shown",
            "field-copy",
            "field-site-trailing",
            "toolbar-cast",
        ],
        expected_surface: ExpectedSurface::Solid,
        button_selector: Some("toolbar-cast"),
    };
    crate::sidebar::motion_clock::step_by_hand();
    dispatch_mouse_move(&browser, cx, cast_btn);
    cx.run_until_parked();
    for _ in 0..6 {
        crate::sidebar::motion_clock::advance(FRAME);
        cx.executor().advance_clock(FRAME);
        cx.run_until_parked();
        let _ = capture_single_frame(&browser, cx, 0, "warmup", &cast_spec);
    }
    cx.run_until_parked();
    browser.host.take_calls();
    let mut cast_frames = Vec::new();
    cast_frames.push(capture_single_frame(
        &browser,
        cx,
        0,
        "hover-steady",
        &cast_spec,
    ));
    let idx = cast_frames.len();
    cast_frames.push(dispatch_and_capture_first_frame(
        &browser,
        cx,
        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
            button: MouseButton::Left,
            position: cast_btn,
            modifiers: Modifiers::none(),
            click_count: 1,
            first_mouse: false,
        }),
        idx,
        "cast-open-down",
        &cast_spec,
    ));
    cx.run_until_parked();
    let idx = cast_frames.len();
    cast_frames.push(dispatch_and_capture_first_frame(
        &browser,
        cx,
        gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
            button: MouseButton::Left,
            position: cast_btn,
            modifiers: Modifiers::none(),
            click_count: 1,
        }),
        idx,
        "cast-open-up",
        &cast_spec,
    ));
    cx.run_until_parked();
    assert!(
        browser
            .host
            .take_calls()
            .contains(&HostCall::Cast(tab.clone())),
        "clicking toolbar-cast must request HostCall::Cast"
    );
    browser.act(
        cx,
        Action::SetPopover {
            window: browser.window.clone(),
            popover: Some(Popover::Cast(tab.clone(), 1)),
        },
    );
    advance_and_capture(&browser, cx, &mut cast_frames, "cast-open", &cast_spec, 6);
    assert!(matches!(
        browser
            .state()
            .window(browser.window.as_str())
            .and_then(|w| w.chrome.popover.clone()),
        Some(Popover::Cast(..))
    ));
    assert!(
        debug_bounds_now(&browser, cx, "cast-popover").is_some(),
        "cast popover must render before dismissal"
    );
    let idx = cast_frames.len();
    cast_frames.push(dispatch_and_capture_first_frame(
        &browser,
        cx,
        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
            button: MouseButton::Left,
            position: cast_btn,
            modifiers: Modifiers::none(),
            click_count: 1,
            first_mouse: false,
        }),
        idx,
        "cast-close-frame-0",
        &cast_spec,
    ));
    cx.run_until_parked();
    let idx = cast_frames.len();
    cast_frames.push(capture_single_frame(
        &browser,
        cx,
        idx,
        "cast-close-frame-1",
        &cast_spec,
    ));
    dispatch_mouse_up(&browser, cx, cast_btn, MouseButton::Left);
    advance_and_capture(&browser, cx, &mut cast_frames, "cast-settle", &cast_spec, 6);
    crate::sidebar::motion_clock::run_freely();
    assert_eq!(
        browser
            .state()
            .window(browser.window.as_str())
            .and_then(|w| w.chrome.popover.clone()),
        None
    );
    assert!(
        debug_bounds_now(&browser, cx, "cast-popover").is_none(),
        "cast popover must close after dismissal"
    );
    assert_clean_film(&cast_spec, &cast_frames);

    browser.host.set_cast_panel(tab, None);
    browser.new_tab(cx, "");
    browser.redraw(cx);
    let (_, empty_ext_btn) =
        hover_field_and_find(&browser, cx, "arc-address", "toolbar-extensions");
    let empty_left = browser
        .bounds(cx, "arc-address")
        .expect("arc-address")
        .origin
        + point(px(16.0), px(16.0));
    let empty_spec = FlickerSpec {
        name: "empty tab sidebar field extensions menu toggle",
        field_selector: "arc-address",
        watched_selectors: vec!["sidebar-field-extensions", "toolbar-extensions"],
        expected_surface: ExpectedSurface::Solid,
        button_selector: None,
    };
    let empty_frames = drive_hover_open_close_film(
        &browser,
        cx,
        &empty_spec,
        ToggleClicks {
            hover: empty_ext_btn,
            open: empty_ext_btn,
            close: empty_left,
            right_click_open: false,
        },
        |b, cx| assert!(b.view(cx, |v| v.ui().menu.is_some())),
        |b, cx| assert!(b.view(cx, |v| v.ui().menu.is_none())),
    );
    assert_clean_film(&empty_spec, &empty_frames);
}

#[gpui::test]
fn sidebar_extension_popup_dismiss_never_flickers(cx: &mut TestAppContext) {
    let browser = Browser::open_with(cx, |host| {
        host.set_extensions(vec![pinned_extension("ext-a", "Alpha", 0)]);
    });
    setting(&browser, cx, "addressBar", "sidebar");
    setting(&browser, cx, "addressBarButtons", "hover");
    setting(&browser, cx, "showBookmarks", false);
    let tab = browser.new_tab(cx, "https://x.com/home");
    browser.redraw(cx);

    let (_, action_btn) = hover_field_and_find(&browser, cx, "arc-address", "toolbar-action:ext-a");
    let spec = FlickerSpec {
        name: "sidebar extension popup open and dismiss",
        field_selector: "arc-address",
        watched_selectors: vec![
            "url-trail-shown",
            "field-copy",
            "field-site-trailing",
            "toolbar-action:ext-a",
        ],
        expected_surface: ExpectedSurface::Solid,
        button_selector: None,
    };

    crate::sidebar::motion_clock::step_by_hand();
    {
        let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
        visual.simulate_mouse_move(action_btn, None, Modifiers::none());
        visual.run_until_parked();
    }
    browser.host.take_calls();

    let mut frames = Vec::new();
    frames.push(capture_single_frame(&browser, cx, 0, "hover-steady", &spec));

    let idx = frames.len();
    frames.push(dispatch_and_capture_first_frame(
        &browser,
        cx,
        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
            button: MouseButton::Left,
            position: action_btn,
            modifiers: Modifiers::none(),
            click_count: 1,
            first_mouse: false,
        }),
        idx,
        "popup-open-down",
        &spec,
    ));
    cx.run_until_parked();
    let idx = frames.len();
    frames.push(dispatch_and_capture_first_frame(
        &browser,
        cx,
        gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
            button: MouseButton::Left,
            position: action_btn,
            modifiers: Modifiers::none(),
            click_count: 1,
        }),
        idx,
        "popup-open-up",
        &spec,
    ));
    cx.run_until_parked();
    assert!(
        browser.host.take_calls().contains(&HostCall::Extension {
            tab,
            extension: "ext-a".into(),
        }),
        "clicking toolbar-action:ext-a must request HostCall::Extension"
    );

    browser.host.set_extension_popup(
        browser.window.clone(),
        Some(ExtensionPopupView {
            extension_id: "ext-a".into(),
            name: "Alpha".into(),
            view: None,
            size: (280.0, 220.0),
            sized: true,
        }),
    );
    advance_and_capture(&browser, cx, &mut frames, "popup-open", &spec, 6);
    assert!(
        browser.host.extension_popup(&browser.window).is_some(),
        "extension popup must be open in host before dismissal"
    );
    assert!(
        debug_bounds_now(&browser, cx, "extension-popup").is_some(),
        "extension popup must render before dismissal"
    );

    let idx = frames.len();
    frames.push(dispatch_and_capture_first_frame(
        &browser,
        cx,
        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
            button: MouseButton::Left,
            position: action_btn,
            modifiers: Modifiers::none(),
            click_count: 1,
            first_mouse: false,
        }),
        idx,
        "popup-close-frame-0",
        &spec,
    ));
    cx.run_until_parked();
    let idx = frames.len();
    frames.push(capture_single_frame(
        &browser,
        cx,
        idx,
        "popup-close-frame-1",
        &spec,
    ));
    dispatch_mouse_up(&browser, cx, action_btn, MouseButton::Left);
    advance_and_capture(&browser, cx, &mut frames, "popup-settle", &spec, 6);
    crate::sidebar::motion_clock::run_freely();
    assert!(
        browser.host.extension_popup(&browser.window).is_none(),
        "extension popup must close in host after dismissal"
    );
    assert!(
        debug_bounds_now(&browser, cx, "extension-popup").is_none(),
        "extension popup must unmount after dismissal"
    );

    assert_clean_film(&spec, &frames);
}

#[gpui::test]
fn toolbar_site_controls_zoom_popups_and_url_menu_never_flicker(cx: &mut TestAppContext) {
    for glass in [false, true] {
        let browser = Browser::open(cx);
        VisualTestContext::from_window(browser.handle.into(), cx).composite_mac_glass(glass);
        crate::look::note_liquid_glass_available(glass);
        setting(&browser, cx, "addressBar", "toolbar");
        setting(&browser, cx, "addressBarButtons", "hover");
        setting(&browser, cx, "showBookmarks", false);
        setting(
            &browser,
            cx,
            "glassTintAmount",
            if glass { 0.5 } else { 0.0 },
        );
        if glass {
            setting(&browser, cx, "appearance", "dark");
        }
        let tab = browser.new_tab(cx, "https://x.com/home");
        browser.act(
            cx,
            Action::SetZoom {
                tab: tab.clone(),
                zoom: 1.25,
            },
        );
        browser.host.set_site_page(
            tab,
            Some(SitePage {
                popups: vec![BlockedPopupItem {
                    id: "p1".into(),
                    url: "https://popup.example".into(),
                    origin: "https://x.com".into(),
                }],
                ..SitePage::default()
            }),
        );
        browser.redraw(cx);

        let (_, site_btn) = hover_field_and_find(&browser, cx, "url-field", "url-site-controls");
        let site_spec = FlickerSpec {
            name: if glass {
                "toolbar site controls toggle (glass)"
            } else {
                "toolbar site controls toggle (classic)"
            },
            field_selector: "url-field",
            watched_selectors: vec![
                "url-trail-shown",
                "url-copy",
                "url-site-controls",
                "url-zoom",
            ],
            expected_surface: ExpectedSurface::Solid,
            button_selector: Some("url-site-controls"),
        };
        let site_frames = drive_hover_open_close_film(
            &browser,
            cx,
            &site_spec,
            ToggleClicks {
                hover: site_btn,
                open: site_btn,
                close: site_btn,
                right_click_open: false,
            },
            |b, _| {
                assert_eq!(
                    b.state()
                        .window(b.window.as_str())
                        .and_then(|w| w.chrome.popover.clone()),
                    Some(Popover::SiteControls)
                );
            },
            |b, _| {
                assert_eq!(
                    b.state()
                        .window(b.window.as_str())
                        .and_then(|w| w.chrome.popover.clone()),
                    None
                );
            },
        );
        assert_clean_film(&site_spec, &site_frames);

        if !glass {
            let (_, zoom_btn) = hover_field_and_find(&browser, cx, "url-field", "url-zoom");
            let zoom_spec = FlickerSpec {
                name: "toolbar zoom popover toggle",
                field_selector: "url-field",
                watched_selectors: vec![
                    "url-trail-shown",
                    "url-copy",
                    "url-site-controls",
                    "url-zoom",
                ],
                expected_surface: ExpectedSurface::Solid,
                button_selector: Some("url-zoom"),
            };
            let zoom_frames = drive_hover_open_close_film(
                &browser,
                cx,
                &zoom_spec,
                ToggleClicks {
                    hover: zoom_btn,
                    open: zoom_btn,
                    close: zoom_btn,
                    right_click_open: false,
                },
                |b, _| {
                    assert_eq!(
                        b.state()
                            .window(b.window.as_str())
                            .and_then(|w| w.chrome.popover.clone()),
                        Some(Popover::Zoom)
                    );
                },
                |b, _| {
                    assert_eq!(
                        b.state()
                            .window(b.window.as_str())
                            .and_then(|w| w.chrome.popover.clone()),
                        None
                    );
                },
            );
            assert_clean_film(&zoom_spec, &zoom_frames);

            let (field_center, _) = hover_field_and_find(&browser, cx, "url-field", "url-copy");
            let popups_spec = FlickerSpec {
                name: "toolbar blocked popups dismiss from url field",
                field_selector: "url-field",
                watched_selectors: vec![
                    "url-trail-shown",
                    "url-copy",
                    "url-site-controls",
                    "url-zoom",
                ],
                expected_surface: ExpectedSurface::Solid,
                button_selector: None,
            };
            crate::sidebar::motion_clock::step_by_hand();
            {
                let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
                visual.simulate_mouse_move(field_center, None, Modifiers::none());
                visual.run_until_parked();
            }
            let mut popups_frames = Vec::new();
            popups_frames.push(capture_single_frame(
                &browser,
                cx,
                0,
                "hover-steady",
                &popups_spec,
            ));
            browser
                .handle
                .update(cx, |view, window, cx| {
                    view.handle(Msg::TogglePopover(Popover::BlockedPopups), window, cx)
                })
                .expect("open");
            advance_and_capture(
                &browser,
                cx,
                &mut popups_frames,
                "popups-open",
                &popups_spec,
                4,
            );
            assert_eq!(
                browser
                    .state()
                    .window(browser.window.as_str())
                    .and_then(|w| w.chrome.popover.clone()),
                Some(Popover::BlockedPopups)
            );
            assert!(
                debug_bounds_now(&browser, cx, "site-blocked-popups").is_some(),
                "blocked popups popover must render before dismissal"
            );
            let idx = popups_frames.len();
            popups_frames.push(dispatch_and_capture_first_frame(
                &browser,
                cx,
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    button: MouseButton::Left,
                    position: field_center,
                    modifiers: Modifiers::none(),
                    click_count: 1,
                    first_mouse: false,
                }),
                idx,
                "popups-close-0",
                &popups_spec,
            ));
            cx.run_until_parked();
            let idx = popups_frames.len();
            popups_frames.push(capture_single_frame(
                &browser,
                cx,
                idx,
                "popups-close-1",
                &popups_spec,
            ));
            dispatch_mouse_up(&browser, cx, field_center, MouseButton::Left);
            advance_and_capture(
                &browser,
                cx,
                &mut popups_frames,
                "popups-settle",
                &popups_spec,
                4,
            );
            crate::sidebar::motion_clock::run_freely();
            assert_eq!(
                browser
                    .state()
                    .window(browser.window.as_str())
                    .and_then(|w| w.chrome.popover.clone()),
                None
            );
            assert!(
                debug_bounds_now(&browser, cx, "site-blocked-popups").is_none(),
                "blocked popups popover must unmount after dismissal"
            );
            assert_clean_film(&popups_spec, &popups_frames);

            let hidden_spec = FlickerSpec {
                name: "toolbar hidden elements dismiss from url field",
                field_selector: "url-field",
                watched_selectors: vec![
                    "url-trail-shown",
                    "url-copy",
                    "url-site-controls",
                    "url-zoom",
                ],
                expected_surface: ExpectedSurface::Solid,
                button_selector: None,
            };
            crate::sidebar::motion_clock::step_by_hand();
            dispatch_mouse_move(&browser, cx, field_center);
            cx.run_until_parked();
            let mut hidden_frames = Vec::new();
            hidden_frames.push(capture_single_frame(
                &browser,
                cx,
                0,
                "hover-steady",
                &hidden_spec,
            ));
            browser
                .handle
                .update(cx, |view, window, cx| {
                    view.handle(
                        Msg::TogglePopover(Popover::Custom(
                            crate::site::render::HIDDEN_ELEMENTS_POPOVER.into(),
                        )),
                        window,
                        cx,
                    )
                })
                .expect("open");
            advance_and_capture(
                &browser,
                cx,
                &mut hidden_frames,
                "hidden-open",
                &hidden_spec,
                4,
            );
            assert_eq!(
                browser
                    .state()
                    .window(browser.window.as_str())
                    .and_then(|w| w.chrome.popover.clone()),
                Some(Popover::Custom(
                    crate::site::render::HIDDEN_ELEMENTS_POPOVER.into()
                ))
            );
            assert!(
                debug_bounds_now(&browser, cx, "site-hidden-elements").is_some(),
                "hidden elements popover must render before dismissal"
            );
            let idx = hidden_frames.len();
            hidden_frames.push(dispatch_and_capture_first_frame(
                &browser,
                cx,
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    button: MouseButton::Left,
                    position: field_center,
                    modifiers: Modifiers::none(),
                    click_count: 1,
                    first_mouse: false,
                }),
                idx,
                "hidden-close-0",
                &hidden_spec,
            ));
            cx.run_until_parked();
            let idx = hidden_frames.len();
            hidden_frames.push(capture_single_frame(
                &browser,
                cx,
                idx,
                "hidden-close-1",
                &hidden_spec,
            ));
            dispatch_mouse_up(&browser, cx, field_center, MouseButton::Left);
            advance_and_capture(
                &browser,
                cx,
                &mut hidden_frames,
                "hidden-settle",
                &hidden_spec,
                12,
            );
            crate::sidebar::motion_clock::run_freely();
            assert_eq!(
                browser
                    .state()
                    .window(browser.window.as_str())
                    .and_then(|w| w.chrome.popover.clone()),
                None
            );
            assert!(
                debug_bounds_now(&browser, cx, "site-hidden-elements").is_none(),
                "hidden elements popover must unmount after dismissal"
            );
            assert_clean_film(&hidden_spec, &hidden_frames);

            let field_left = browser.bounds(cx, "url-field").expect("url-field").origin
                + point(px(16.0), px(14.0));
            let copy_center = browser.bounds(cx, "url-copy").expect("url-copy").center();
            let elsewhere_spec = FlickerSpec {
                name: "toolbar site controls close from url-copy area",
                field_selector: "url-field",
                watched_selectors: vec![
                    "url-trail-shown",
                    "url-copy",
                    "url-site-controls",
                    "url-zoom",
                ],
                expected_surface: ExpectedSurface::Solid,
                button_selector: None,
            };
            let elsewhere_frames = drive_hover_open_close_film(
                &browser,
                cx,
                &elsewhere_spec,
                ToggleClicks {
                    hover: site_btn,
                    open: site_btn,
                    close: copy_center,
                    right_click_open: false,
                },
                |b, _| {
                    assert_eq!(
                        b.state()
                            .window(b.window.as_str())
                            .and_then(|w| w.chrome.popover.clone()),
                        Some(Popover::SiteControls)
                    );
                },
                |b, _| {
                    assert_eq!(
                        b.state()
                            .window(b.window.as_str())
                            .and_then(|w| w.chrome.popover.clone()),
                        None
                    );
                },
            );
            assert_clean_film(&elsewhere_spec, &elsewhere_frames);

            let menu_spec = FlickerSpec {
                name: "toolbar url context menu open and close",
                field_selector: "url-field",
                watched_selectors: vec![
                    "url-trail-shown",
                    "url-copy",
                    "url-site-controls",
                    "url-zoom",
                ],
                expected_surface: ExpectedSurface::Solid,
                button_selector: None,
            };
            let menu_frames = drive_hover_open_close_film(
                &browser,
                cx,
                &menu_spec,
                ToggleClicks {
                    hover: field_center,
                    open: field_center,
                    close: field_left,
                    right_click_open: true,
                },
                |b, cx| assert!(b.view(cx, |v| v.ui().menu.is_some())),
                |b, cx| assert!(b.view(cx, |v| v.ui().menu.is_none())),
            );
            assert_clean_film(&menu_spec, &menu_frames);
        }
    }
}

#[gpui::test]
fn clicking_outside_search_bar_to_close_popover_collapses_cleanly_without_stuck_hover(
    cx: &mut TestAppContext,
) {
    for (mode, field, button) in [
        ("sidebar", "arc-address", "field-site-trailing"),
        ("toolbar", "url-field", "url-site-controls"),
    ] {
        let browser = Browser::open(cx);
        setting(&browser, cx, "addressBar", mode);
        setting(&browser, cx, "addressBarButtons", "hover");
        browser.new_tab(cx, "https://x.com/home");
        browser.redraw(cx);

        let (_, btn_center) = hover_field_and_find(&browser, cx, field, button);
        let outside = browser
            .bounds(cx, "content-card")
            .expect("content-card")
            .center();
        {
            let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
            visual.simulate_click(btn_center, Modifiers::none());
            visual.run_until_parked();
        }
        assert_eq!(
            browser
                .state()
                .window(browser.window.as_str())
                .and_then(|w| w.chrome.popover.clone()),
            Some(Popover::SiteControls)
        );
        {
            let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
            visual.simulate_mouse_move(outside, None, Modifiers::none());
            visual.simulate_click(outside, Modifiers::none());
            visual.run_until_parked();
        }
        browser.redraw(cx);
        assert_eq!(
            browser
                .state()
                .window(browser.window.as_str())
                .and_then(|w| w.chrome.popover.clone()),
            None
        );
        assert!(
            !browser.view(cx, |v| v.ui().url_hover),
            "{mode}: url_hover must clear when dismissed from outside"
        );
        assert!(
            browser.bounds(cx, button).is_none(),
            "{mode}: {button} must collapse when dismissed from outside"
        );
        assert!(
            browser.bounds(cx, "url-trail-shown").is_none(),
            "{mode}: url trail must collapse when dismissed from outside"
        );
    }
}

#[gpui::test]
fn escape_while_pointer_rests_on_search_bar_never_bounces(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    setting(&browser, cx, "addressBar", "sidebar");
    setting(&browser, cx, "addressBarButtons", "hover");
    browser.new_tab(cx, "https://x.com/home");
    browser.redraw(cx);

    let (_, btn_center) = hover_field_and_find(&browser, cx, "arc-address", "field-site-trailing");
    {
        let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
        visual.simulate_click(btn_center, Modifiers::none());
        visual.run_until_parked();
    }
    assert_eq!(
        browser
            .state()
            .window(browser.window.as_str())
            .and_then(|w| w.chrome.popover.clone()),
        Some(Popover::SiteControls)
    );
    let spec = FlickerSpec {
        name: "escape dismisses without bounce",
        field_selector: "arc-address",
        watched_selectors: vec!["url-trail-shown", "field-site-trailing"],
        expected_surface: ExpectedSurface::None,
        button_selector: None,
    };
    let mut frames = Vec::new();
    let baseline = capture_single_frame(&browser, cx, 0, "before-escape", &spec);
    assert!(
        baseline.selectors.contains_key("field-site-trailing"),
        "field-site-trailing must be visible before Escape"
    );
    assert!(
        baseline.selectors.contains_key("url-trail-shown"),
        "url-trail-shown must be visible before Escape"
    );
    frames.push(baseline);

    let escape = gpui::Keystroke::parse("escape").expect("escape");
    let idx = frames.len();
    frames.push(dispatch_and_capture_first_frame(
        &browser,
        cx,
        gpui::PlatformInput::KeyDown(gpui::KeyDownEvent {
            keystroke: escape.clone(),
            is_held: false,
            prefer_character_input: false,
        }),
        idx,
        "escape-down-frame-0",
        &spec,
    ));
    cx.run_until_parked();
    let idx = frames.len();
    frames.push(dispatch_and_capture_first_frame(
        &browser,
        cx,
        gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke: escape }),
        idx,
        "escape-up-frame-0",
        &spec,
    ));
    cx.run_until_parked();
    assert_eq!(
        browser
            .state()
            .window(browser.window.as_str())
            .and_then(|w| w.chrome.popover.clone()),
        None,
        "Escape key event must close Site Controls"
    );
    for _ in 0..8 {
        let idx = frames.len();
        frames.push(capture_single_frame(
            &browser,
            cx,
            idx,
            "after-escape",
            &spec,
        ));
        cx.run_until_parked();
    }
    for sel in ["field-site-trailing", "url-trail-shown"] {
        let mut transitions = 0usize;
        for pair in frames.windows(2) {
            let a = pair[0].selectors.contains_key(sel);
            let b = pair[1].selectors.contains_key(sel);
            if a != b {
                transitions += 1;
            }
        }
        assert!(
            transitions <= 1,
            "{sel} visibility bounced {transitions} times across Escape dismissal: {frames:?}"
        );
    }
}

#[test]
fn flicker_catcher_self_tests_flag_transient_button_trail_fill_and_jump_regressions() {
    let field_rect = Bounds {
        origin: point(px(8.0), px(46.0)),
        size: size(px(220.0), px(32.0)),
    };
    let shrunk_field = Bounds {
        origin: point(px(8.0), px(46.0)),
        size: size(px(210.0), px(32.0)),
    };
    let rect = Bounds {
        origin: point(px(12.0), px(50.0)),
        size: size(px(24.0), px(24.0)),
    };
    let shifted = Bounds {
        origin: point(px(20.0), px(50.0)),
        size: size(px(24.0), px(24.0)),
    };
    let lit = Hsla {
        h: 0.0,
        s: 0.0,
        l: 0.9,
        a: 0.16,
    };
    let rest = Hsla {
        h: 0.0,
        s: 0.0,
        l: 0.9,
        a: 0.05,
    };
    let make = |frame: usize,
                has_btn: bool,
                has_trail: bool,
                fill: Option<Hsla>,
                glass: Option<Hsla>,
                btn_alpha: f32,
                field_bounds: Bounds<Pixels>,
                btn_bounds: Bounds<Pixels>| {
        let mut selectors = HashMap::new();
        selectors.insert("arc-address", field_bounds);
        if has_btn {
            selectors.insert("field-site-trailing", btn_bounds);
        }
        if has_trail {
            selectors.insert("url-trail-shown", rect);
        }
        FrameSnapshot {
            frame,
            phase: "test",
            selectors,
            field_fill: fill,
            field_glass_tint: glass,
            button_fill_alpha: btn_alpha,
        }
    };
    let spec = FlickerSpec {
        name: "synthetic",
        field_selector: "arc-address",
        watched_selectors: vec!["url-trail-shown", "field-site-trailing"],
        expected_surface: ExpectedSurface::Solid,
        button_selector: Some("field-site-trailing"),
    };

    let clean = vec![
        make(0, true, true, Some(lit), None, 0.14, field_rect, rect),
        make(1, true, true, Some(lit), None, 0.14, field_rect, rect),
        make(2, true, true, Some(lit), None, 0.14, field_rect, rect),
    ];
    assert_eq!(check_no_flicker(&spec, &clean), Vec::<String>::new());

    let dropped_button = vec![
        make(0, true, true, Some(lit), None, 0.14, field_rect, rect),
        make(1, false, false, Some(rest), None, 0.0, field_rect, rect),
        make(2, true, true, Some(lit), None, 0.14, field_rect, rect),
    ];
    let errs = check_no_flicker(&spec, &dropped_button);
    assert!(
        errs.iter()
            .any(|e| e.contains("field-site-trailing") && e.contains("flickered")),
        "{errs:?}"
    );
    assert!(
        errs.iter()
            .any(|e| e.contains("url-trail-shown") && e.contains("flickered")),
        "{errs:?}"
    );
    assert!(
        errs.iter().any(|e| e.contains("solid fill flickered")),
        "{errs:?}"
    );
    assert!(
        errs.iter()
            .any(|e| e.contains("hovered button") && e.contains("dipped")),
        "{errs:?}"
    );

    let permanent_button_drop = vec![
        make(0, true, true, Some(lit), None, 0.14, field_rect, rect),
        make(1, true, true, Some(lit), None, 0.0, field_rect, rect),
        make(2, true, true, Some(lit), None, 0.0, field_rect, rect),
    ];
    let perm_errs = check_no_flicker(&spec, &permanent_button_drop);
    assert!(
        perm_errs
            .iter()
            .any(|e| e.contains("hovered button") && e.contains("stayed off")),
        "{perm_errs:?}"
    );

    let missing_baseline_btn_fill = vec![
        make(0, true, true, Some(lit), None, 0.0, field_rect, rect),
        make(1, true, true, Some(lit), None, 0.0, field_rect, rect),
    ];
    let base_btn_errs = check_no_flicker(&spec, &missing_baseline_btn_fill);
    assert!(
        base_btn_errs
            .iter()
            .any(|e| e.contains("missing hover fill")),
        "{base_btn_errs:?}"
    );

    let jumped = vec![
        make(0, true, true, Some(lit), None, 0.14, field_rect, rect),
        make(1, true, true, Some(lit), None, 0.14, field_rect, shifted),
        make(2, true, true, Some(lit), None, 0.14, field_rect, rect),
    ];
    let jump_errs = check_no_flicker(&spec, &jumped);
    assert!(
        jump_errs.iter().any(|e| e.contains("jumped")),
        "{jump_errs:?}"
    );

    let field_shrunk = vec![
        make(0, true, true, Some(lit), None, 0.14, field_rect, rect),
        make(1, true, true, Some(lit), None, 0.14, shrunk_field, rect),
        make(2, true, true, Some(lit), None, 0.14, field_rect, rect),
    ];
    let field_errs = check_no_flicker(&spec, &field_shrunk);
    assert!(
        field_errs
            .iter()
            .any(|e| e.contains("arc-address") && e.contains("jumped")),
        "{field_errs:?}"
    );

    let missing_surface = vec![
        make(0, true, true, None, None, 0.14, field_rect, rect),
        make(1, true, true, None, None, 0.14, field_rect, rect),
    ];
    let surf_errs = check_no_flicker(&spec, &missing_surface);
    assert!(
        surf_errs
            .iter()
            .any(|e| e.contains("missing expected solid fill")),
        "{surf_errs:?}"
    );

    let glass_spec = FlickerSpec {
        expected_surface: ExpectedSurface::Glass,
        ..spec
    };
    let solid_instead_of_glass = vec![
        make(0, true, true, Some(lit), None, 0.14, field_rect, rect),
        make(1, true, true, Some(lit), None, 0.14, field_rect, rect),
    ];
    let glass_errs = check_no_flicker(&glass_spec, &solid_instead_of_glass);
    assert!(
        glass_errs
            .iter()
            .any(|e| e.contains("missing expected glass tint")),
        "{glass_errs:?}"
    );
}
