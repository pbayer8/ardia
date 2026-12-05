use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ardia_state::TabId;
use ardia_state::actions::Action;
use ardia_state::settings::SettingsPatch;
use ardia_state::windows::WindowKind;
use ardia_theme::layout::{DEFAULT_SIDEBAR_WIDTH, SIDEBAR_MIN_WIDTH};
use gpui::{
    Context, Focusable, IntoElement, Modifiers, MouseButton, ParentElement, Render, Styled,
    TestAppContext, VisualTestContext, Window, div, prelude::*, px,
};

use super::support::Browser;
use crate::content::toolbar::{items_fitting, sidebar_field_row};
use crate::host::UiHost;
use crate::keybindings::{command_bindings, fixed_bindings};
use crate::look::{Look, Palette};
use crate::primitives::controls::{
    Checkbox, IconButton, PillButton, PopUp, PushButton, StepperButton, TextButton, Toggle,
};
use crate::primitives::icons::Icon;
use crate::settings::rows::Pane;
use crate::settings::subpages::Detail;
use crate::settings::{SettingsDestination, SettingsWindowView};
use crate::sidebar::dock_drag;
use crate::sidebar::header::{
    HeaderButton, IndicatorShape, indicator_room, indicator_shape, nav_buttons_fitting, toggle_x,
};
use crate::sidebar::update_button::{Fit, fit_for};
use crate::{BrowserWindowView, OpenWindowTarget, open_browser_window, open_settings_window};

fn dark_palette() -> Palette {
    let state = ardia_state::BrowserState::from_session(
        ardia_state::persistence::session::SessionData::fresh(
            ardia_state::persistence::session::LoadOptions::default(),
        ),
        0,
    );
    Look::new(&state, "missing", gpui::WindowAppearance::Dark).p
}

struct DisabledButtonsHost {
    parent_left: Arc<AtomicUsize>,
    parent_right: Arc<AtomicUsize>,
    parent_middle: Arc<AtomicUsize>,
    child_click: Arc<AtomicUsize>,
    child_right: Arc<AtomicUsize>,
}

impl Render for DisabledButtonsHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let p = dark_palette();
        let pl = Arc::clone(&self.parent_left);
        let pr = Arc::clone(&self.parent_right);
        let pm = Arc::clone(&self.parent_middle);
        let cc = Arc::clone(&self.child_click);
        let cr = Arc::clone(&self.child_right);

        div()
            .id("disabled-parent")
            .size_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .p(px(12.))
            .on_mouse_down(MouseButton::Left, move |_, _, _| {
                pl.fetch_add(1, Ordering::SeqCst);
            })
            .on_mouse_down(MouseButton::Right, move |_, _, _| {
                pr.fetch_add(1, Ordering::SeqCst);
            })
            .on_mouse_down(MouseButton::Middle, move |_, _, _| {
                pm.fetch_add(1, Ordering::SeqCst);
            })
            .child(
                div().debug_selector(|| "disabled-icon-btn".into()).child(
                    IconButton::new("disabled-icon-btn", Icon::Reload, &p)
                        .disabled(true)
                        .on_click({
                            let cc = Arc::clone(&cc);
                            move |_, _, _| {
                                cc.fetch_add(1, Ordering::SeqCst);
                            }
                        })
                        .on_context_menu(move |_, _, _| {
                            cr.fetch_add(1, Ordering::SeqCst);
                        }),
                ),
            )
            .child(
                div().debug_selector(|| "disabled-text-btn".into()).child(
                    TextButton::new("disabled-text-btn", "Action", &p)
                        .disabled(true)
                        .on_click({
                            let cc = Arc::clone(&cc);
                            move |_, _, _| {
                                cc.fetch_add(1, Ordering::SeqCst);
                            }
                        }),
                ),
            )
            .child(
                div().debug_selector(|| "disabled-pill-btn".into()).child(
                    PillButton::new("disabled-pill-btn", "Pill", &p)
                        .disabled(true)
                        .on_click({
                            let cc = Arc::clone(&cc);
                            move |_, _, _| {
                                cc.fetch_add(1, Ordering::SeqCst);
                            }
                        }),
                ),
            )
            .child(
                div()
                    .debug_selector(|| "disabled-stepper-btn".into())
                    .child(
                        StepperButton::new("disabled-stepper-btn", Icon::Plus, "Add", &p)
                            .disabled(true)
                            .on_click({
                                let cc = Arc::clone(&cc);
                                move |_, _, _| {
                                    cc.fetch_add(1, Ordering::SeqCst);
                                }
                            }),
                    ),
            )
            .child(
                div().debug_selector(|| "disabled-push-btn".into()).child(
                    PushButton::new("disabled-push-btn", "Save", &p)
                        .disabled(true)
                        .on_click({
                            let cc = Arc::clone(&cc);
                            move |_, _, _| {
                                cc.fetch_add(1, Ordering::SeqCst);
                            }
                        }),
                ),
            )
            .child(
                div().debug_selector(|| "disabled-toggle-btn".into()).child(
                    Toggle::new("disabled-toggle-btn", false, &p)
                        .disabled(true)
                        .on_toggle({
                            let cc = Arc::clone(&cc);
                            move |_, _, _| {
                                cc.fetch_add(1, Ordering::SeqCst);
                            }
                        }),
                ),
            )
            .child(
                div().debug_selector(|| "disabled-check-btn".into()).child(
                    Checkbox::new("disabled-check-btn", false, "Disabled", &p)
                        .disabled(true)
                        .on_toggle({
                            let cc = Arc::clone(&cc);
                            move |_, _, _| {
                                cc.fetch_add(1, Ordering::SeqCst);
                            }
                        }),
                ),
            )
            .child(
                div().debug_selector(|| "disabled-popup-btn".into()).child(
                    PopUp::new("disabled-popup-btn", "Menu", &p)
                        .disabled(true)
                        .on_click(move |_, _, _| {
                            cc.fetch_add(1, Ordering::SeqCst);
                        }),
                ),
            )
    }
}

#[gpui::test]
fn disabled_control_buttons_and_forms_block_left_right_and_middle_click_leaks(
    cx: &mut TestAppContext,
) {
    let parent_left = Arc::new(AtomicUsize::new(0));
    let parent_right = Arc::new(AtomicUsize::new(0));
    let parent_middle = Arc::new(AtomicUsize::new(0));
    let child_click = Arc::new(AtomicUsize::new(0));
    let child_right = Arc::new(AtomicUsize::new(0));

    let (handle, visual) = cx.add_window_view({
        let parent_left = Arc::clone(&parent_left);
        let parent_right = Arc::clone(&parent_right);
        let parent_middle = Arc::clone(&parent_middle);
        let child_click = Arc::clone(&child_click);
        let child_right = Arc::clone(&child_right);
        move |_, _| DisabledButtonsHost {
            parent_left,
            parent_right,
            parent_middle,
            child_click,
            child_right,
        }
    });
    visual.refresh().unwrap();

    for selector in [
        "disabled-icon-btn",
        "disabled-text-btn",
        "disabled-pill-btn",
        "disabled-stepper-btn",
        "disabled-push-btn",
        "disabled-toggle-btn",
        "disabled-check-btn",
        "disabled-popup-btn",
    ] {
        let bounds = visual
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} must be rendered"));
        let center = bounds.center();
        for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
            visual.simulate_mouse_down(center, button, Modifiers::none());
            visual.simulate_mouse_up(center, button, Modifiers::none());
            visual.run_until_parked();
        }
    }

    assert_eq!(
        parent_left.load(Ordering::SeqCst),
        0,
        "disabled controls must not leak left-clicks to parent container"
    );
    assert_eq!(
        parent_right.load(Ordering::SeqCst),
        0,
        "disabled controls must not leak right-clicks to parent container"
    );
    assert_eq!(
        parent_middle.load(Ordering::SeqCst),
        0,
        "disabled controls must not leak middle-clicks to parent container"
    );
    assert_eq!(
        child_click.load(Ordering::SeqCst),
        0,
        "disabled controls must not invoke on_click or on_toggle"
    );
    assert_eq!(
        child_right.load(Ordering::SeqCst),
        0,
        "disabled controls must not invoke on_context_menu"
    );
    let _ = handle;
}

struct BrowserMiddleClickObserver {
    child: gpui::Entity<crate::BrowserWindowView>,
    parent_middle: Arc<AtomicUsize>,
}

impl Render for BrowserMiddleClickObserver {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let parent_middle = Arc::clone(&self.parent_middle);
        div()
            .size_full()
            .on_mouse_down(MouseButton::Middle, move |_, _, _| {
                parent_middle.fetch_add(1, Ordering::SeqCst);
            })
            .child(self.child.clone())
    }
}

#[gpui::test]
fn disabled_arc_reload_and_history_buttons_do_not_leak_right_click_to_sidebar_header(
    cx: &mut TestAppContext,
) {
    cx.update(crate::bind_global_keybindings);
    let host = crate::mock::MockUiHost::fresh();
    let window_id = host
        .open_window(WindowKind::Main, Some(""))
        .expect("a window");
    let shared: Arc<dyn crate::UiHost> = host.clone();
    let parent_middle = Arc::new(AtomicUsize::new(0));
    let (handle, visual) = cx.add_window_view({
        let parent_middle = Arc::clone(&parent_middle);
        move |window, cx| {
            let child = cx.new(|cx| crate::BrowserWindowView::new(shared, window_id, window, cx));
            BrowserMiddleClickObserver {
                child,
                parent_middle,
            }
        }
    });
    visual.update(|window, _| window.activate_window());
    host.store()
        .dispatch(Action::UpdateSettings {
            patch: SettingsPatch::new()
                .set("addressBar", "sidebar")
                .set("sidebarWidth", 240),
            from_sync: false,
        })
        .unwrap();
    visual.refresh().unwrap();
    visual.run_until_parked();

    for selector in ["arc-back", "arc-forward", "arc-reload"] {
        let at = visual
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} must be visible in wide Arc sidebar"))
            .center();
        for button in [MouseButton::Right, MouseButton::Middle] {
            visual.simulate_mouse_down(at, button, Modifiers::none());
            visual.simulate_mouse_up(at, button, Modifiers::none());
            visual.run_until_parked();
        }
        visual.refresh().unwrap();
        let menu_open = visual.update(|_, cx| handle.read(cx).child.read(cx).ui.menu.is_some());
        assert!(
            !menu_open,
            "disabled {selector} must not leak right-click to sidebar-header context menu"
        );
        assert_eq!(
            parent_middle.load(Ordering::SeqCst),
            0,
            "disabled {selector} must not leak middle-click to parent container"
        );
    }

    let back_bounds = visual.debug_bounds("arc-back").expect("arc-back");
    let probe = gpui::point(back_bounds.origin.x - gpui::px(8.0), back_bounds.center().y);
    visual.simulate_mouse_down(probe, MouseButton::Middle, Modifiers::none());
    visual.simulate_mouse_up(probe, MouseButton::Middle, Modifiers::none());
    visual.run_until_parked();
    assert!(
        parent_middle.load(Ordering::SeqCst) > 0,
        "parent middle-click observer must observe unstopped middle clicks on the sidebar header"
    );
}

#[gpui::test]
fn incognito_profile_indicator_does_not_leak_right_click_to_sidebar_header(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open(cx);
    let incognito = browser
        .host
        .store()
        .dispatch(Action::OpenWindow {
            kind: WindowKind::Incognito,
            profile: None,
            url: None,
            frame: None,
        })
        .unwrap()
        .window
        .unwrap();
    let shared: Arc<dyn UiHost> = browser.host;
    let handle = cx
        .update(|cx| {
            open_browser_window(
                shared,
                OpenWindowTarget {
                    window_id: incognito,
                    host_window: None,
                    background: false,
                },
                cx,
            )
        })
        .expect("incognito window opens")
        .downcast::<BrowserWindowView>()
        .expect("browser view");
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.refresh().unwrap();

    let bounds = visual
        .debug_bounds("profile-indicator")
        .or_else(|| visual.debug_bounds("profile-indicator-icon"))
        .expect("incognito profile indicator rendered");
    visual.simulate_mouse_down(bounds.center(), MouseButton::Right, Modifiers::none());
    visual.simulate_mouse_up(bounds.center(), MouseButton::Right, Modifiers::none());
    visual.run_until_parked();

    let menu_open = handle
        .read_with(cx, |view, _| view.ui.menu.is_some())
        .expect("open");
    assert!(
        !menu_open,
        "non-interactive incognito indicator must not leak right-click to sidebar-header"
    );
}

#[gpui::test]
fn settings_escape_from_focused_input_closes_dropdown_before_sheet_and_search(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open(cx);
    let shared: Arc<dyn UiHost> = browser.host;
    let handle = cx
        .update(|cx| open_settings_window(shared, cx))
        .expect("settings opens")
        .downcast::<SettingsWindowView>()
        .expect("settings view");
    cx.run_until_parked();

    handle
        .update(cx, |view, window, cx| {
            view.open_clean_up_sheet(window, cx);
            view.menu = Some("cleanUpUnit".into());
            cx.notify();
        })
        .expect("open");
    cx.run_until_parked();

    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.refresh().unwrap();
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();

    let (menu_after_first, sheet_after_first) = handle
        .read_with(cx, |view, _| (view.menu.clone(), view.clean_up_sheet))
        .expect("open");
    assert_eq!(
        menu_after_first, None,
        "first Escape with sheet_amount focused closes open dropdown menu first"
    );
    assert!(
        sheet_after_first.is_some(),
        "clean_up_sheet stays open while its dropdown menu dismisses first"
    );

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    let sheet_after_second = handle
        .read_with(cx, |view, _| view.clean_up_sheet)
        .expect("open");
    assert_eq!(sheet_after_second, None, "second Escape closes sheet");

    handle
        .update(cx, |view, window, cx| {
            view.search
                .update(cx, |input, cx| input.set_text("zoom", false, cx));
            view.query = "zoom".into();
            view.scale_menu = true;
            crate::primitives::text_input::focus_input(&view.search, window, cx);
            cx.notify();
        })
        .expect("open");
    cx.run_until_parked();

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    let (scale_after_first, query_after_first) = handle
        .read_with(cx, |view, _| (view.scale_menu, view.query.clone()))
        .expect("open");
    assert!(
        !scale_after_first,
        "first Escape with search focused dismisses open interface size menu"
    );
    assert_eq!(
        query_after_first, "zoom",
        "search query stays intact until scale menu is dismissed"
    );

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    let query_after_second = handle
        .read_with(cx, |view, _| view.query.clone())
        .expect("open");
    assert!(
        query_after_second.is_empty(),
        "second Escape clears focused search input"
    );

    handle
        .update(cx, |view, window, cx| {
            crate::settings::automations::run(view, "automations:addRule", window, cx);
            crate::settings::automations::run(view, "automations:ruleKind:site", window, cx);
            crate::primitives::text_input::focus_input(
                &view.automations.fields.rule_text,
                window,
                cx,
            );
            view.menu = Some("auto:ruleKind".into());
            cx.notify();
        })
        .expect("open");
    cx.run_until_parked();
    visual.refresh().unwrap();

    let rule_input_focused = handle
        .update(cx, |view, window, cx| {
            view.automations
                .fields
                .rule_text
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        })
        .expect("open");
    assert!(
        rule_input_focused,
        "Add Rule condition input must be focused before sending Escape"
    );

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    let (rule_menu_after_first, rule_sheet_after_first) = handle
        .read_with(cx, |view, _| {
            (view.menu.clone(), view.automations.has_sheet())
        })
        .expect("open");
    assert_eq!(
        rule_menu_after_first, None,
        "first Escape with Add Rule input focused closes open dropdown menu first"
    );
    assert!(
        rule_sheet_after_first,
        "Add Rule sheet stays open until its dropdown menu dismisses first"
    );

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    let rule_sheet_after_second = handle
        .read_with(cx, |view, _| view.automations.has_sheet())
        .expect("open");
    assert!(
        !rule_sheet_after_second,
        "second Escape closes Add Rule sheet"
    );

    handle
        .update(cx, |view, window, cx| {
            crate::settings::subpages::run(view, "settings:sub:card:new", window, cx);
            view.menu = Some("cardMonth".into());
            cx.notify();
        })
        .expect("open");
    cx.run_until_parked();
    visual.refresh().unwrap();

    let card_input_focused = handle
        .update(cx, |view, window, cx| {
            view.sub
                .fields
                .first()
                .is_some_and(|input| input.read(cx).focus_handle(cx).is_focused(window))
        })
        .expect("open");
    assert!(
        card_input_focused,
        "Add Card field must be focused before sending Escape"
    );

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    let (card_menu_after_first, card_sheet_after_first) = handle
        .read_with(cx, |view, _| (view.menu.clone(), view.sub.sheet_open()))
        .expect("open");
    assert_eq!(
        card_menu_after_first, None,
        "first Escape with Add Card input focused closes open Month dropdown first"
    );
    assert!(
        card_sheet_after_first,
        "Add Card sheet stays open until its dropdown menu dismisses first"
    );

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    let card_sheet_after_second = handle
        .read_with(cx, |view, _| view.sub.sheet_open())
        .expect("open");
    assert!(
        !card_sheet_after_second,
        "second Escape closes Add Card sheet"
    );

    handle
        .update(cx, |view, window, cx| {
            view.open_clean_up_sheet(window, cx);
            view.scale_menu = true;
            cx.notify();
        })
        .expect("open");
    cx.run_until_parked();
    visual.refresh().unwrap();

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    let (scale_after_sheet_esc, sheet_after_scale_esc) = handle
        .read_with(cx, |view, _| (view.scale_menu, view.clean_up_sheet))
        .expect("open");
    assert!(
        !scale_after_sheet_esc,
        "first Escape closes open interface-size menu before closing sheet"
    );
    assert!(
        sheet_after_scale_esc.is_some(),
        "clean_up_sheet stays open while interface-size menu dismisses first"
    );
}

#[gpui::test]
fn settings_sections_arrive_and_default_keybindings_build_cleanly(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let shared: Arc<dyn UiHost> = browser.host;
    let handle = cx
        .update(|cx| open_settings_window(Arc::clone(&shared), cx))
        .expect("settings opens")
        .downcast::<SettingsWindowView>()
        .expect("settings view");
    cx.run_until_parked();

    for (section, expected_pane, expected_detail) in [
        ("filterlists", Pane::General, Some(Detail::FilterLists)),
        ("crashdetails", Pane::Advanced, Some(Detail::CrashDetails)),
        ("otherengines", Pane::Profiles, Some(Detail::OtherEngines)),
    ] {
        let dest = SettingsDestination::from_section(section, None)
            .unwrap_or_else(|| panic!("{section} must resolve"));
        assert_eq!(dest.pane, expected_pane);
        assert_eq!(dest.detail, expected_detail);
        cx.update(|cx| crate::settings::request(dest, cx));
        cx.run_until_parked();
        let (pane, detail) = handle
            .read_with(cx, |view, _| (view.pane, view.sub.detail.clone()))
            .expect("open");
        assert_eq!(pane, expected_pane, "arriving at {section}");
        assert_eq!(detail, expected_detail, "arriving detail for {section}");
    }

    for spec in ardia_state::commands::COMMANDS {
        for raw in spec.keys {
            let parsed = ardia_state::shortcuts::Shortcut::parse_glyphs(raw).unwrap_or_else(|| {
                panic!(
                    "command {} default key {raw:?} must parse",
                    spec.command.id()
                )
            });
            assert!(
                crate::keybindings::keystroke(&parsed).is_some(),
                "command {} default key {raw:?} must convert to a GPUI keystroke",
                spec.command.id()
            );
        }
    }

    let state = shared.store().snapshot();
    let platform = ardia_state::shortcuts::Platform::current();
    let sources = ardia_state::shortcuts::default_sources(platform, &state.profile_order);
    let map = crate::keybindings::resolve_bindings(&sources, &state.settings.shortcuts);
    let bindings = cx.read(|cx| command_bindings(&sources, &map, cx));
    assert!(
        !bindings.is_empty(),
        "default GPUI command keybindings must be non-empty"
    );
    for source in &sources {
        for shortcut in map.bindings(&source.id) {
            let keys = crate::keybindings::keystroke(shortcut).unwrap_or_else(|| {
                panic!(
                    "default shortcut {:?} for {} must map to a valid GPUI keystroke",
                    shortcut, source.id
                )
            });
            cx.read(|cx| {
                gpui::KeyBinding::load(
                    &keys,
                    crate::keybindings::action_for(&source.id),
                    None,
                    false,
                    None,
                    cx,
                )
                .unwrap_or_else(|error| {
                    panic!(
                        "default shortcut {keys} for {} failed to load in GPUI: {error}",
                        source.id
                    )
                });
            });
        }
    }
    assert!(
        !fixed_bindings().is_empty(),
        "fixed GPUI keybindings must be non-empty"
    );
}

#[test]
fn narrow_sidebar_width_budgets_never_overflow_160pt_or_190pt() {
    for width in [SIDEBAR_MIN_WIDTH, DEFAULT_SIDEBAR_WIDTH, 220.0, 260.0] {
        for downloads in [false, true] {
            let room = indicator_room(width, downloads);
            assert!(
                room >= 0.0 && room < width,
                "indicator_room({width}, {downloads}) = {room} out of bounds"
            );
            let fit = fit_for(room, 72.0, 26.0);
            let update_slot = match fit {
                Fit::Label => 72.0,
                Fit::Icon => 26.0,
            };
            assert!(
                update_slot <= room + 0.01,
                "update button slot {update_slot} overflows room {room} at width {width}"
            );
            let remaining = room - update_slot;
            let shape = indicator_shape(remaining, 180.0, true);
            match shape {
                IndicatorShape::Name(w) => assert!(
                    w <= remaining + 0.01,
                    "indicator name width {w} overflows remaining {remaining}"
                ),
                IndicatorShape::Icon => assert!(remaining >= 26.0),
                IndicatorShape::Hidden => {}
            }
        }

        for fullscreen in [false, true] {
            let tx = toggle_x(fullscreen);
            let (buttons, step) = nav_buttons_fitting(width, true, tx);
            assert!(
                !buttons.is_empty() && buttons.len() <= 3,
                "nav_buttons_fitting at {width} fullscreen={fullscreen}: {buttons:?}"
            );
            assert_eq!(buttons[0], HeaderButton::Back);
            let occupied = tx + 28.0 + (buttons.len() as f32) * step;
            assert!(
                occupied <= width + 32.0,
                "header nav occupied width {occupied} exceeds budget at sidebar width {width}"
            );
        }

        let field_width = (width - 18.0).max(0.0);
        let available = (field_width - 13.0 - 44.0).max(0.0);
        let row = sidebar_field_row();
        let max_ext = items_fitting(&row, available);
        if max_ext > 0 {
            let occupied = (max_ext as f32) * row.extension_button
                + ((max_ext - 1) as f32) * ardia_theme::layout::toolbar::ITEM_GAP;
            assert!(
                occupied <= available + 0.01,
                "items_fitting(&row, {available}) returned {max_ext} occupying {occupied}pt"
            );
        }
    }
}

#[test]
fn multi_window_dock_drag_keeps_overlapping_windows_isolated() {
    let w1 = "overlap-w1";
    let w2 = "overlap-w2";
    let t1 = TabId::new("t1");
    let t2 = TabId::new("t2");
    let t3 = TabId::new("t3");
    let t4 = TabId::new("t4");

    dock_drag::begin(w1, 0, vec![vec![t1], vec![t2]], true, 10.0);
    dock_drag::begin(w2, 1, vec![vec![t3], vec![t4]], true, 50.0);

    dock_drag::forget_window(w1);
    assert!(
        dock_drag::kept_for(w1).iter().all(|(_, count)| *count == 0),
        "forgetting w1 clears w1 dock drag state"
    );
    assert!(
        dock_drag::kept_for(w2).iter().any(|(_, count)| *count > 0),
        "forgetting w1 leaves overlapping window w2 dock drag intact"
    );
    dock_drag::forget_window(w2);
}

fn skip_literal_or_comment_ui(bytes: &[u8], i: usize) -> Option<usize> {
    let b = bytes[i];
    if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
        let mut j = i + 2;
        while j < bytes.len() && bytes[j] != b'\n' {
            j += 1;
        }
        return Some(j);
    }
    if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
        let mut j = i + 2;
        let mut nested = 1u32;
        while j + 1 < bytes.len() && nested > 0 {
            if bytes[j] == b'/' && bytes[j + 1] == b'*' {
                nested += 1;
                j += 2;
            } else if bytes[j] == b'*' && bytes[j + 1] == b'/' {
                nested -= 1;
                j += 2;
            } else {
                j += 1;
            }
        }
        return Some(j);
    }
    if (b == b'r' || b == b'b') && i + 1 < bytes.len() {
        let mut j = i + 1;
        if b == b'b' && bytes[j] == b'r' {
            j += 1;
        }
        if b == b'r' || j > i + 1 {
            let mut hashes = 0usize;
            while j < bytes.len() && bytes[j] == b'#' {
                hashes += 1;
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'"' {
                j += 1;
                while j < bytes.len() {
                    if bytes[j] == b'"' {
                        let mut close = 0usize;
                        while close < hashes
                            && j + 1 + close < bytes.len()
                            && bytes[j + 1 + close] == b'#'
                        {
                            close += 1;
                        }
                        if close == hashes {
                            j += 1 + hashes;
                            return Some(j);
                        }
                    }
                    j += 1;
                }
                return Some(bytes.len());
            }
        }
    }
    if b == b'"' {
        let mut j = i + 1;
        while j < bytes.len() {
            if bytes[j] == b'\\' {
                j += 2;
            } else if bytes[j] == b'"' {
                return Some(j + 1);
            } else {
                j += 1;
            }
        }
        return Some(bytes.len());
    }
    if b == b'\'' {
        if i + 2 < bytes.len() && bytes[i + 1] == b'\\' {
            let mut j = i + 3;
            while j < bytes.len() && bytes[j] != b'\'' && j < i + 12 {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'\'' {
                return Some(j + 1);
            }
        } else if i + 2 < bytes.len() && bytes[i + 2] == b'\'' {
            return Some(i + 3);
        }
    }
    None
}

fn skip_rust_item_ui(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    let mut brace_depth = 0i32;
    let mut paren_depth = 0i32;
    let mut bracket_depth = 0i32;
    let mut angle_depth = 0i32;
    let mut saw_brace = false;
    let header_end = bytes[start..]
        .iter()
        .position(|&b| matches!(b, b'{' | b'}' | b';' | b','))
        .map_or(bytes.len(), |p| start + p)
        .min(start + 96);
    let header = std::str::from_utf8(&bytes[start..header_end]).unwrap_or("");
    let is_block_item = header.split_whitespace().take(4).any(|tok| {
        matches!(
            tok,
            "fn" | "mod" | "impl" | "struct" | "enum" | "trait" | "union"
        )
    });
    while i < bytes.len() {
        if let Some(next) = skip_literal_or_comment_ui(bytes, i) {
            i = next;
            continue;
        }
        match bytes[i] {
            b'{' => {
                brace_depth += 1;
                saw_brace = true;
            }
            b'}' => {
                if !saw_brace
                    && !is_block_item
                    && paren_depth == 0
                    && bracket_depth == 0
                    && angle_depth == 0
                {
                    return i;
                }
                brace_depth -= 1;
                if saw_brace && brace_depth <= 0 {
                    return i + 1;
                }
            }
            b'(' => paren_depth += 1,
            b')' => paren_depth = (paren_depth - 1).max(0),
            b'[' => bracket_depth += 1,
            b']' => bracket_depth = (bracket_depth - 1).max(0),
            b'<' if !saw_brace => angle_depth += 1,
            b'>' if !saw_brace && (i == 0 || bytes[i - 1] != b'-') => {
                angle_depth = (angle_depth - 1).max(0);
            }
            b';' if !saw_brace && paren_depth == 0 && bracket_depth == 0 => {
                return i + 1;
            }
            b',' if !saw_brace
                && !is_block_item
                && paren_depth == 0
                && bracket_depth == 0
                && angle_depth == 0 =>
            {
                return i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    bytes.len()
}

fn split_cfg_args_ui(expr: &str) -> Vec<&str> {
    let bytes = expr.as_bytes();
    let mut args = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    let mut idx = 0;
    while idx < bytes.len() {
        if let Some(next) = skip_literal_or_comment_ui(bytes, idx) {
            idx = next;
            continue;
        }
        match bytes[idx] {
            b'(' => depth += 1,
            b')' => depth -= 1,
            b',' if depth == 0 => {
                let part = expr[start..idx].trim();
                if !part.is_empty() {
                    args.push(part);
                }
                start = idx + 1;
            }
            _ => {}
        }
        idx += 1;
    }
    let tail = expr[start..].trim();
    if !tail.is_empty() {
        args.push(tail);
    }
    args
}

fn strip_cfg_call_ui<'a>(expr: &'a str, name: &str) -> Option<&'a str> {
    expr.strip_prefix(name)?
        .trim_start()
        .strip_prefix('(')?
        .strip_suffix(')')
}

fn cfg_expr_requires_test_ui(expr: &str) -> bool {
    let expr = expr.trim();
    if expr == "test" {
        return true;
    }
    if let Some(inner) = strip_cfg_call_ui(expr, "all") {
        return split_cfg_args_ui(inner)
            .into_iter()
            .any(cfg_expr_requires_test_ui);
    }
    if let Some(inner) = strip_cfg_call_ui(expr, "any") {
        let args = split_cfg_args_ui(inner);
        return !args.is_empty() && args.into_iter().all(cfg_expr_requires_test_ui);
    }
    false
}

fn cfg_test_attr_end_ui(bytes: &[u8], start: usize) -> Option<usize> {
    if bytes.get(start) != Some(&b'#') {
        return None;
    }
    let mut scan = start + 1;
    while scan < bytes.len() && bytes[scan].is_ascii_whitespace() {
        scan += 1;
    }
    if bytes.get(scan) != Some(&b'[') {
        return None;
    }
    let mut i = scan;
    let mut bracket = 0i32;
    while i < bytes.len() {
        if let Some(next) = skip_literal_or_comment_ui(bytes, i) {
            i = next;
            continue;
        }
        if bytes[i] == b'[' {
            bracket += 1;
        } else if bytes[i] == b']' {
            bracket -= 1;
            if bracket <= 0 {
                let end = i + 1;
                let inside = std::str::from_utf8(&bytes[scan + 1..i]).ok()?.trim();
                let after_cfg = inside.strip_prefix("cfg")?.trim_start();
                let inner = after_cfg.strip_prefix('(')?.strip_suffix(')')?;
                return cfg_expr_requires_test_ui(inner).then_some(end);
            }
        }
        i += 1;
    }
    None
}

fn strip_cfg_test_items_ui(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut out = String::with_capacity(source.len());
    let mut i = 0;
    while i < bytes.len() {
        if let Some(next) = skip_literal_or_comment_ui(bytes, i) {
            for &b in &bytes[i..next] {
                out.push(if b == b'\n' { '\n' } else { ' ' });
            }
            i = next;
            continue;
        }
        if let Some(attr_end) = cfg_test_attr_end_ui(bytes, i) {
            let line_start = bytes[..i]
                .iter()
                .rposition(|&b| b == b'\n')
                .map_or(0, |p| p + 1);
            let only_ws_before = bytes[line_start..i]
                .iter()
                .all(|&b| b == b' ' || b == b'\t');
            if only_ws_before {
                let mut after = attr_end;
                loop {
                    while after < bytes.len() && bytes[after].is_ascii_whitespace() {
                        after += 1;
                    }
                    if after + 1 < bytes.len()
                        && bytes[after] == b'/'
                        && (bytes[after + 1] == b'/' || bytes[after + 1] == b'*')
                        && let Some(next) = skip_literal_or_comment_ui(bytes, after)
                    {
                        after = next;
                        continue;
                    }
                    if after + 1 < bytes.len() && bytes[after] == b'#' && bytes[after + 1] == b'[' {
                        let mut bracket = 0i32;
                        while after < bytes.len() {
                            if let Some(next) = skip_literal_or_comment_ui(bytes, after) {
                                after = next;
                                continue;
                            }
                            if bytes[after] == b'[' {
                                bracket += 1;
                            } else if bytes[after] == b']' {
                                bracket -= 1;
                                if bracket <= 0 {
                                    after += 1;
                                    break;
                                }
                            }
                            after += 1;
                        }
                        continue;
                    }
                    break;
                }
                i = skip_rust_item_ui(bytes, after);
                continue;
            }
        }
        let ch = source[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn has_unsorted_window_rect_hit_test(source: &str) -> bool {
    let prod = strip_cfg_test_items_ui(source);
    let compact: String = prod.chars().filter(|c| !c.is_whitespace()).collect();
    let has_window_rect_map = compact.contains("HashMap<WindowId,ScreenRect>")
        || compact.contains("HashMap<WindowId,ScreenRect,>")
        || compact.contains("HashMap<WindowId,Bounds<")
        || compact.contains("HashMap<String,ScreenRect>")
        || compact.contains("HashMap<String,ScreenRect,>");
    has_window_rect_map
        && (compact.contains(".iter().find(")
            || compact.contains(".iter().find_map(")
            || compact.contains(".values().find(")
            || compact.contains(".values().find_map("))
}

#[test]
fn no_new_unsorted_hashmap_window_rect_hit_test_in_ardia_ui() {
    use crate::sidebar::strip_drag;

    let spaced_cfg_test = concat!(
        "#[cfg (test)]\n",
        "fn helper(rects: &HashMap<WindowId, ScreenRect>) { let _ = rects.iter().find(|_| true); }\n",
    );
    assert!(
        !has_unsorted_window_rect_hit_test(spaced_cfg_test),
        "guard must recognize whitespace-separated #[cfg (test)] attributes"
    );

    let spaced_all_cfg_test = concat!(
        "#[cfg(all (test, unix))]\n",
        "fn helper(rects: &HashMap<WindowId, ScreenRect>) { let _ = rects.values().find(|_| true); }\n",
    );
    assert!(
        !has_unsorted_window_rect_hit_test(spaced_all_cfg_test),
        "guard must recognize whitespace before nested all(...) predicate parens"
    );

    let spaced_any_prod_cfg = concat!(
        "#[cfg(any (test, target_os = \"macos\"))]\n",
        "fn prod_hit(rects: &HashMap<WindowId, ScreenRect>) { let _ = rects.values().find(|_| true); }\n",
    );
    assert!(
        has_unsorted_window_rect_hit_test(spaced_any_prod_cfg),
        "guard must keep any (test, target_os = \"macos\") visible as production code"
    );

    for values_find in [
        "fn hit(rects: &HashMap<WindowId, ScreenRect>) { let _ = rects.values().find(|_| true); }\n",
        "fn hit(rects: &HashMap<WindowId, ScreenRect,>) { let _ = rects.values().find(|_| true); }\n",
    ] {
        assert!(
            has_unsorted_window_rect_hit_test(values_find),
            "guard must detect unordered HashMap selection via .values().find(...) for {values_find}"
        );
    }

    for (first_id, second_id) in [("overlap-a", "overlap-b"), ("overlap-b", "overlap-a")] {
        let front = ardia_state::WindowId::new(first_id);
        let behind = ardia_state::WindowId::new(second_id);
        let tab = TabId::new("drag-tab");
        strip_drag::note_bounds(
            &front,
            strip_drag::ScreenRect {
                x: 0.0,
                y: 0.0,
                w: 400.0,
                h: 400.0,
            },
        );
        strip_drag::note_bounds(
            &behind,
            strip_drag::ScreenRect {
                x: 100.0,
                y: 0.0,
                w: 500.0,
                h: 400.0,
            },
        );
        strip_drag::moved(&front, &tab, (200.0, 50.0));
        assert!(
            strip_drag::incoming(&behind, &[]).is_none(),
            "point inside overlapping source window ({first_id}) must not route to behind window ({second_id})"
        );
        strip_drag::moved(&front, &tab, (500.0, 50.0));
        assert_eq!(
            strip_drag::incoming(&behind, &[]),
            Some((400.0, 50.0)),
            "point outside source window ({first_id}) must fall back to behind window ({second_id})"
        );
        let _ = strip_drag::release(&front, &[]);
        strip_drag::forget_window(&front);
        strip_drag::forget_window(&behind);
    }
    let after_test_field = concat!(
        "struct S {\n    rects: HashMap<WindowId, ScreenRect>,\n    #[cfg(test)]\n    flag: bool\n}\n",
        "fn hit(s: &S) { let _ = s.rects.iter().find(|_| true); }\n",
    );
    assert!(
        has_unsorted_window_rect_hit_test(after_test_field),
        "guard must still inspect production code following a trailing #[cfg(test)] field without comma"
    );

    let prod_any_cfg = concat!(
        "#[cfg(all(unix, any(test, target_os = \"macos\")))]\n",
        "fn hit(rects: &HashMap<WindowId, ScreenRect>) { let _ = rects.iter().find(|_| true); }\n",
    );
    assert!(
        has_unsorted_window_rect_hit_test(prod_any_cfg),
        "guard must not strip production items gated by any(test, target_os = ...)"
    );

    let quoted_comma_cfg = concat!(
        "#[cfg(all(unix, review_mode = \"a,test,b\"))]\n",
        "fn hit(rects: &HashMap<WindowId, ScreenRect>) { let _ = rects.iter().find(|_| true); }\n",
    );
    assert!(
        has_unsorted_window_rect_hit_test(quoted_comma_cfg),
        "guard must not split commas inside quoted cfg string values"
    );

    let raw_string_cfg = concat!(
        "#[cfg(all(unix, review_mode = r#\"a\",test,\"b\"#))]\n",
        "fn hit(rects: &HashMap<WindowId, ScreenRect>) { let _ = rects.iter().find(|_| true); }\n",
    );
    assert!(
        has_unsorted_window_rect_hit_test(raw_string_cfg),
        "guard must not split raw string cfg values"
    );

    let doc_bracket_attr_on_test = concat!(
        "#[cfg(test)]\n#[doc = r#\"[\"#]\nfn helper() {}\n",
        "fn hit(rects: &HashMap<WindowId, ScreenRect>) { let _ = rects.iter().find(|_| true); }\n",
    );
    assert!(
        has_unsorted_window_rect_hit_test(doc_bracket_attr_on_test),
        "guard must not lose bracket balance on raw-string attributes attached to a test item"
    );

    let comment_between_test_attrs = concat!(
        "#[cfg(test)]\n",
        "/",
        "/ note\n",
        "#[doc = stringify!({ example })]\n",
        "fn helper(rects: &HashMap<WindowId, ScreenRect>) { let _ = rects.iter().find(|_| true); }\n",
    );
    assert!(
        !has_unsorted_window_rect_hit_test(comment_between_test_attrs),
        "guard must skip comments between #[cfg(test)] and subsequent attributes"
    );

    fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if path.file_name().and_then(|n| n.to_str()) == Some("tests") {
                    continue;
                }
                collect(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    collect(&root.join("src"), &mut files);
    files.sort();

    let mut offenders = Vec::new();
    for path in files {
        let rel = path
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let text = std::fs::read_to_string(&path).expect("read ui file");
        if rel == "src/sidebar/strip_drag.rs" {
            let prod = strip_cfg_test_items_ui(&text);
            assert!(
                prod.contains("c.from") && prod.contains("return Some(source)"),
                "strip_drag.rs must prioritize source window before scanning other windows"
            );
            continue;
        }
        if has_unsorted_window_rect_hit_test(&text) {
            offenders.push(rel);
        }
    }
    assert!(
        offenders.is_empty(),
        "unsorted HashMap window-rect hit-testing found in ardia-ui (must prioritize source window / z-order): {offenders:?}"
    );
}
