use gpui::{AppContext as _, TestAppContext, VisualTestContext, point, px};

use crate::tests::support::Browser;

fn browser_with_tabs(cx: &mut TestAppContext) -> Browser {
    let browser = Browser::open(cx);
    browser.act(
        cx,
        ardia_state::Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new().set("tabSwitcherOrder", "inOrder"),
            from_sync: false,
        },
    );
    for i in 0..3 {
        browser.new_tab(cx, &format!("https://site{i}.example/"));
    }
    browser
}

fn open(browser: &Browser, cx: &mut TestAppContext) {
    browser.keys(cx, "ctrl-tab");
    std::thread::sleep(
        crate::sidebar::tab_switcher::SHOW_AFTER + std::time::Duration::from_millis(20),
    );
    browser.redraw(cx);
    assert!(
        browser.bounds(cx, "tab-switcher").is_some(),
        "the switcher shows"
    );
}

fn slot(browser: &Browser) -> usize {
    let active = browser.active();
    browser
        .state()
        .view_tabs(browser.window.as_str(), None)
        .iter()
        .position(|tab| tab.id == active)
        .expect("the active tab is in the strip")
}

fn picked_after(cx: &mut TestAppContext, keys: &str) -> usize {
    let browser = browser_with_tabs(cx);
    open(&browser, cx);
    if !keys.is_empty() {
        browser.keys(cx, keys);
    }
    browser.keys(cx, "enter");
    browser.redraw(cx);
    assert!(
        browser.bounds(cx, "tab-switcher").is_none(),
        "Return picks and closes"
    );
    slot(&browser)
}

#[gpui::test]
fn the_arrow_keys_move_the_open_switchers_pick(cx: &mut TestAppContext) {
    let first = picked_after(cx, "");
    let moved = picked_after(cx, "right");
    assert_ne!(first, moved, "→ moves the pick before Return takes it");
    let back = picked_after(cx, "right left");
    assert_eq!(first, back, "← moves it back");
}

#[gpui::test]
fn the_preview_highlight_follows_mouse_moves_across_card_gaps(cx: &mut TestAppContext) {
    use crate::sidebar::tab_switcher::{CARD, GAP, PAD, peek};

    let browser = browser_with_tabs(cx);
    open(&browser, cx);
    let panel = browser.bounds(cx, "tab-switcher").expect("the switcher");
    let current = || peek(browser.window.as_str()).expect("the switcher");
    let left = panel.origin.x + crate::scale::px(PAD) + px(0.5);
    let card = crate::scale::px(CARD);
    let gap = crate::scale::px(GAP);
    let initial = current().index;
    let stride = card + gap;
    let first = (initial + 1) % current().ids.len();
    let second = if first == 0 { 1 } else { first - 1 };
    let move_to = |cx: &mut TestAppContext, x| {
        let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
        visual.simulate_mouse_move(point(x, panel.center().y), None, gpui::Modifiers::control());
        visual.run_until_parked();
        browser.redraw(cx);
    };
    let center = |index| left + stride * index as f32 + card / 2.0;
    move_to(cx, center(first));
    assert_eq!(current().index, first);
    move_to(
        cx,
        left + stride * first.min(second) as f32 + card + gap / 2.0,
    );
    assert_eq!(current().index, first);
    move_to(cx, center(second));
    assert_eq!(current().index, second);

    browser.keys(cx, "ctrl-right");
    browser.redraw(cx);
    assert_ne!(current().index, second);
    move_to(cx, center(second) + px(1.));
    assert_eq!(current().index, second);

    let expected = current().ids[second].clone();
    browser.keys(cx, "ctrl-enter");
    assert_eq!(browser.active(), expected);
}

#[gpui::test]
fn a_mouse_move_before_the_repaint_after_a_row_closes_picks_the_card_under_it(
    cx: &mut TestAppContext,
) {
    use crate::sidebar::tab_switcher::{move_focus, peek};

    let browser = browser_with_tabs(cx);
    open(&browser, cx);
    let window_key = browser.window.as_str().to_owned();
    let selected = || {
        let open = peek(&window_key).expect("the switcher");
        open.ids[open.index].clone()
    };
    let active = browser.active();
    let ids = peek(&window_key).expect("the switcher").ids;
    let closing = (0..ids.len().saturating_sub(2))
        .find(|&i| ids[i..i + 3].iter().all(|id| *id != active))
        .expect("three cards in a row that are not the active tab");
    let (closed, next, after) = (
        ids[closing].clone(),
        ids[closing + 1].clone(),
        ids[closing + 2].clone(),
    );
    let center = |cx: &mut TestAppContext, id: &ardia_state::TabId| {
        browser
            .bounds(
                cx,
                Box::leak(format!("switcher-card:{id}").into_boxed_str()),
            )
            .expect("the card")
            .center()
    };
    let (closed_at, next_at) = (center(cx, &closed), center(cx, &next));
    let pointer = |position| {
        gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
            position,
            pressed_button: None,
            modifiers: gpui::Modifiers::control(),
        })
    };
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(closed_at, None, gpui::Modifiers::control());
    browser.redraw(cx);
    assert_eq!(selected(), closed);

    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    let (over_closed, over_next) = visual.update(|window, cx| {
        window.dispatch_keystroke(gpui::Keystroke::parse("ctrl-w").expect("a key"), cx);
        assert!(move_focus(&window_key, 1));
        window.dispatch_event(pointer(closed_at), cx);
        let over_closed = selected();
        window.dispatch_event(pointer(next_at), cx);
        (over_closed, selected())
    });
    assert!(
        browser.state().tab(closed.as_str()).is_none(),
        "the row closed"
    );
    assert_eq!(
        over_closed, after,
        "the closed card's stale picture is ignored"
    );
    assert_eq!(over_next, next, "the card under the pointer is picked");

    browser.redraw(cx);
    browser.keys(cx, "ctrl-enter");
    assert_eq!(browser.active(), next);
}

#[gpui::test]
fn escape_or_a_click_outside_closes_the_switcher_without_switching(cx: &mut TestAppContext) {
    let browser = browser_with_tabs(cx);
    let before = browser.active();
    open(&browser, cx);
    browser.keys(cx, "escape");
    browser.redraw(cx);
    assert!(browser.bounds(cx, "tab-switcher").is_none());
    assert_eq!(browser.active(), before);

    open(&browser, cx);
    let panel = browser.bounds(cx, "tab-switcher").expect("the switcher");
    let outside = point(panel.origin.x, panel.origin.y - px(40.));
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_click(outside, gpui::Modifiers::none());
    visual.run_until_parked();
    browser.redraw(cx);
    assert!(
        browser.bounds(cx, "tab-switcher").is_none(),
        "a click outside the panel closes it"
    );
    assert_eq!(browser.active(), before);
}

#[gpui::test]
fn releasing_control_takes_the_pick_even_while_an_unrelated_option_key_is_held(
    cx: &mut TestAppContext,
) {
    let browser = browser_with_tabs(cx);
    let before = browser.active();
    open(&browser, cx);
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_modifiers_change(gpui::Modifiers {
        control: true,
        alt: true,
        ..gpui::Modifiers::none()
    });
    visual.run_until_parked();
    assert!(
        browser.bounds(cx, "tab-switcher").is_some(),
        "the switcher stays while ⌃ is held"
    );
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_modifiers_change(gpui::Modifiers {
        alt: true,
        ..gpui::Modifiers::none()
    });
    visual.run_until_parked();
    browser.redraw(cx);
    assert!(
        browser.bounds(cx, "tab-switcher").is_none(),
        "releasing ⌃ takes the pick and closes the switcher"
    );
    assert_ne!(browser.active(), before, "the picked tab is shown");
}

#[gpui::test]
fn an_option_switcher_binding_stays_open_until_option_is_released(cx: &mut TestAppContext) {
    let browser = browser_with_tabs(cx);
    browser.act(
        cx,
        ardia_state::Action::SetShortcut {
            id: ardia_state::ctrl_tab_keys::SWITCHER_FORWARD.to_owned(),
            shortcut: ardia_state::shortcuts::Shortcut::parse_glyphs("⌥K"),
        },
    );
    let before = browser.active();
    let is_open = || crate::sidebar::tab_switcher::is_open(browser.window.as_str());
    browser.keys(cx, "alt-k");
    assert!(is_open());

    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_modifiers_change(gpui::Modifiers {
        alt: true,
        control: true,
        ..gpui::Modifiers::none()
    });
    visual.run_until_parked();
    assert!(is_open());
    visual.simulate_modifiers_change(gpui::Modifiers {
        control: true,
        ..gpui::Modifiers::none()
    });
    visual.run_until_parked();
    assert!(!is_open());
    assert_ne!(browser.active(), before);
}

#[gpui::test]
fn a_mouse_switcher_shortcut_follows_the_mouse_chord_instead_of_the_keyboard_binding(
    cx: &mut TestAppContext,
) {
    let browser = browser_with_tabs(cx);
    let before = browser.active();
    let switch_by_mouse = |cx: &mut TestAppContext| {
        browser
            .handle
            .update(cx, |_, window, cx| {
                let action = crate::keybindings::mouse_action_for(
                    ardia_state::ctrl_tab_keys::SWITCHER_FORWARD,
                    1 << 19,
                );
                window.dispatch_action(action, cx);
            })
            .expect("browser window");
    };
    switch_by_mouse(cx);
    let is_open = || crate::sidebar::tab_switcher::is_open(browser.window.as_str());
    assert!(is_open());

    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_modifiers_change(gpui::Modifiers {
        alt: true,
        ..gpui::Modifiers::none()
    });
    visual.run_until_parked();
    assert!(is_open());
    visual.simulate_modifiers_change(gpui::Modifiers::none());
    visual.run_until_parked();
    assert!(!is_open());
    assert_ne!(browser.active(), before);

    let before = browser.active();
    VisualTestContext::from_window(browser.handle.into(), cx).deactivate_window();
    cx.run_until_parked();
    switch_by_mouse(cx);
    assert!(!is_open());
    assert_ne!(browser.active(), before);
}

fn bind_switcher(browser: &Browser, cx: &mut TestAppContext, forward: &str, backward: &str) {
    for (id, glyphs) in [
        ("tabSwitcher:forward", forward),
        ("tabSwitcher:backward", backward),
    ] {
        browser.act(
            cx,
            ardia_state::Action::SetShortcut {
                id: id.into(),
                shortcut: ardia_state::shortcuts::Shortcut::parse_glyphs(glyphs),
            },
        );
    }
    browser.redraw(cx);
}

fn option_held(visual: &mut VisualTestContext, held: bool) {
    visual.simulate_modifiers_change(gpui::Modifiers {
        alt: held,
        ..gpui::Modifiers::none()
    });
    visual.run_until_parked();
}

#[gpui::test]
fn a_switcher_bound_to_option_stays_up_while_option_is_held_and_commits_on_release(
    cx: &mut TestAppContext,
) {
    let browser = browser_with_tabs(cx);
    bind_switcher(&browser, cx, "⌥›", "›");
    let before = browser.active();
    let window = browser.window.as_str();
    let keys = if cfg!(target_os = "macos") {
        "alt-$->›"
    } else {
        "alt-›"
    };

    browser.keys(cx, keys);
    assert!(
        crate::sidebar::tab_switcher::is_open(window),
        "⌥› opens the switcher"
    );
    let first = crate::sidebar::tab_switcher::peek(window)
        .expect("open")
        .index;

    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    option_held(&mut visual, true);
    assert!(
        crate::sidebar::tab_switcher::is_open(window),
        "the switcher stays while ⌥ is held"
    );

    browser.keys(cx, keys);
    let second = crate::sidebar::tab_switcher::peek(window)
        .expect("still open")
        .index;
    assert_ne!(first, second, "a second ⌥› steps to the next tab");
    assert_eq!(
        browser.active(),
        before,
        "nothing is picked while ⌥ is held"
    );

    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    option_held(&mut visual, false);
    browser.redraw(cx);
    assert!(
        !crate::sidebar::tab_switcher::is_open(window),
        "releasing ⌥ closes the switcher"
    );
    assert_ne!(browser.active(), before, "and takes the pick");
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn a_plain_binding_gives_the_focused_page_first_refusal(cx: &mut TestAppContext) {
    let browser = browser_with_tabs(cx);
    bind_switcher(&browser, cx, "⌥›", "ß");
    cx.update(|app| {
        let context = gpui::KeyContext::parse(crate::keybindings::BROWSER_CONTEXT).unwrap();
        let keymap = app.key_bindings();
        let bindings = keymap.borrow();
        let match_for = |key| {
            bindings
                .bindings_for_input(
                    &[gpui::Keystroke::parse(key).unwrap()],
                    std::slice::from_ref(&context),
                )
                .0
                .into_iter()
                .next()
                .expect("a browser binding")
        };
        assert!(
            match_for("alt-s->ß")
                .action()
                .as_any()
                .is::<crate::keybindings::RunCommand>()
        );
        assert!(
            match_for("alt-$->›")
                .action()
                .as_any()
                .is::<crate::keybindings::RunReservedCommand>()
        );
    });
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn an_exact_chord_wins_over_the_glyph_it_types(cx: &mut TestAppContext) {
    let browser = browser_with_tabs(cx);
    bind_switcher(&browser, cx, "⌥›", "⌥$");
    let window = browser.window.as_str();

    browser.keys(cx, "alt-$");
    let exact = crate::sidebar::tab_switcher::peek(window).expect("exact binding");
    browser.keys(cx, "escape");
    browser.keys(cx, "alt-$->›");
    let translated = crate::sidebar::tab_switcher::peek(window).expect("same exact binding");
    assert_eq!(translated.index, exact.index);
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn an_uppercase_option_glyph_matches_its_normalized_binding(cx: &mut TestAppContext) {
    let browser = browser_with_tabs(cx);
    bind_switcher(&browser, cx, "⌥⇧Ø", "⌃⇧⇥");
    let window = browser.window.as_str();

    browser.keys(cx, "alt-shift-o->Ø");
    assert!(crate::sidebar::tab_switcher::is_open(window));
    assert!(browser.view(cx, |view| view.switcher_modifiers.option));
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn a_shifted_glyph_matches_when_macos_folds_shift_into_punctuation(cx: &mut TestAppContext) {
    let browser = browser_with_tabs(cx);
    bind_switcher(&browser, cx, "⌥›", "⌥⇧‹");
    let window = browser.window.as_str();
    let key = gpui::Keystroke::parse("alt-#->‹").unwrap();

    cx.dispatch_keystroke(browser.handle.into(), key.clone());
    assert!(!crate::sidebar::tab_switcher::is_open(window));
    cx.dispatch_keystroke(
        browser.handle.into(),
        gpui::Keystroke {
            shift_consumed: true,
            ..key
        },
    );
    assert!(crate::sidebar::tab_switcher::is_open(window));
    assert!(browser.view(cx, |view| view.switcher_modifiers.option));
}

#[gpui::test]
fn a_switcher_bound_to_command_still_commits_when_command_goes_up_with_option_down(
    cx: &mut TestAppContext,
) {
    let browser = browser_with_tabs(cx);
    bind_switcher(&browser, cx, "⌘›", "⌘⇧›");
    let before = browser.active();
    let window = browser.window.as_str();

    browser.keys(cx, "cmd-›");
    assert!(
        crate::sidebar::tab_switcher::is_open(window),
        "⌘› opens the switcher"
    );

    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    option_held(&mut visual, true);
    browser.redraw(cx);
    assert!(
        !crate::sidebar::tab_switcher::is_open(window),
        "⌥ doesn't hold a switcher that ⌘ opened: ⌘ is up, so it commits"
    );
    assert_ne!(browser.active(), before, "and takes the pick");
}

#[gpui::test]
fn with_control_held_escape_cancels_and_return_or_the_arrows_act(cx: &mut TestAppContext) {
    let browser = browser_with_tabs(cx);
    let before = browser.active();
    open(&browser, cx);
    browser.keys(cx, "ctrl-escape");
    browser.redraw(cx);
    assert!(
        browser.bounds(cx, "tab-switcher").is_none(),
        "⌃Esc cancels while ⌃ is held"
    );
    assert_eq!(browser.active(), before, "⌃Esc doesn't switch");

    open(&browser, cx);
    browser.keys(cx, "ctrl-enter");
    browser.redraw(cx);
    assert!(
        browser.bounds(cx, "tab-switcher").is_none(),
        "⌃Return takes the pick"
    );
    let first_pick = browser.active();
    assert_ne!(first_pick, before);

    let browser = browser_with_tabs(cx);
    open(&browser, cx);
    browser.keys(cx, "ctrl-right");
    browser.keys(cx, "ctrl-enter");
    let moved = slot(&browser);
    let browser = browser_with_tabs(cx);
    open(&browser, cx);
    browser.keys(cx, "ctrl-tab");
    browser.keys(cx, "ctrl-enter");
    assert_eq!(slot(&browser), moved, "⌃→ moves the pick like ⌃Tab again");
}

fn bar_field_focused(browser: &Browser, cx: &mut TestAppContext) -> bool {
    browser
        .handle
        .update(cx, |view, window, cx| {
            gpui::Focusable::focus_handle(&view.panel.input, cx).is_focused(window)
        })
        .expect("open")
}

#[gpui::test]
fn from_a_focused_field_control_return_commits_and_control_escape_gives_the_field_back(
    cx: &mut TestAppContext,
) {
    let browser = browser_with_tabs(cx);
    let before = browser.active();
    browser.keys(cx, "cmd-l");
    browser.typed(cx, "abc");
    assert!(
        bar_field_focused(&browser, cx),
        "the command bar has the keyboard"
    );
    open(&browser, cx);
    browser.keys(cx, "ctrl-escape");
    browser.redraw(cx);
    assert!(browser.bounds(cx, "tab-switcher").is_none(), "⌃Esc cancels");
    assert_eq!(browser.active(), before, "⌃Esc doesn't switch");
    assert!(
        bar_field_focused(&browser, cx),
        "the field that had the keyboard gets it back"
    );

    open(&browser, cx);
    browser.keys(cx, "ctrl-enter");
    browser.redraw(cx);
    assert!(
        browser.bounds(cx, "tab-switcher").is_none(),
        "⌃Return takes the pick"
    );
    assert_ne!(browser.active(), before, "the picked tab is shown");
    let navigated = browser
        .state()
        .tabs
        .values()
        .any(|tab| tab.url.contains("abc"));
    assert!(
        !navigated,
        "⌃Return goes to the switcher, not the field's submit"
    );
}

#[gpui::test]
fn a_browser_shortcut_on_control_return_doesnt_beat_the_open_switcher(cx: &mut TestAppContext) {
    let browser = browser_with_tabs(cx);
    cx.update(|cx| {
        cx.bind_keys([gpui::KeyBinding::new(
            "ctrl-enter",
            crate::keybindings::Dismiss,
            Some(crate::keybindings::BROWSER_CONTEXT),
        )])
    });
    let before = browser.active();
    open(&browser, cx);
    browser.keys(cx, "ctrl-enter");
    browser.redraw(cx);
    assert!(
        browser.bounds(cx, "tab-switcher").is_none(),
        "⌃Return closes it"
    );
    assert_ne!(
        browser.active(),
        before,
        "⌃Return takes the pick instead of running the shortcut bound to it"
    );
}

#[gpui::test]
fn a_click_on_the_page_before_the_panel_is_drawn_cancels_the_switch(cx: &mut TestAppContext) {
    let browser = browser_with_tabs(cx);
    let before = browser.active();
    browser.host.set_native_views(
        before.clone(),
        Some(ardia_engine::NativeViewHandle(
            std::ptr::NonNull::<u8>::dangling().as_ptr().cast(),
        )),
        None,
    );
    browser.redraw(cx);
    let attached = browser
        .handle
        .update(cx, |view, _, cx| {
            view.natives.focus_handle(&before, cx).is_some()
        })
        .expect("the window is open");
    assert!(
        attached,
        "the page's native view is attached, so the press lands on it"
    );
    let page = browser.bounds(cx, "page").expect("the page");
    let key = browser.window.as_str().to_owned();
    cx.update_window(browser.handle.into(), |_, window, cx| {
        window.dispatch_keystroke(gpui::Keystroke::parse("ctrl-tab").expect("a keystroke"), cx);
        assert!(
            crate::sidebar::tab_switcher::is_open(&key),
            "⌃Tab opened the switcher"
        );
        std::thread::sleep(
            crate::sidebar::tab_switcher::SHOW_AFTER + std::time::Duration::from_millis(20),
        );
        window.dispatch_event(
            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                position: page.center(),
                modifiers: gpui::Modifiers::control(),
                button: gpui::MouseButton::Left,
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
    })
    .expect("the window is open");
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_modifiers_change(gpui::Modifiers::none());
    visual.run_until_parked();
    browser.redraw(cx);
    assert!(
        browser.bounds(cx, "tab-switcher").is_none(),
        "the press cancelled the switcher"
    );
    assert_eq!(
        browser.active(),
        before,
        "a press on the page before the panel is drawn cancels, so releasing ⌃ doesn't switch"
    );
}
