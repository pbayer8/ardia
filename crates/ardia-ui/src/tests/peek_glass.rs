use std::time::Duration;

use ardia_state::Action;
use ardia_state::settings::SettingsPatch;
use gpui::{
    AppContext as _, Bounds, Pixels, Rgba, ScaledPixels, TestAppContext, VisualTestContext,
};

use super::support::Browser;
use super::support::MacGlass;
use crate::host::UiHost as _;

const FRAME: Duration = Duration::from_micros(16_667);

#[derive(Debug)]
struct Glass {
    native: usize,
    frost: usize,
}

fn open(cx: &mut TestAppContext, settings: SettingsPatch) -> Browser {
    let browser = Browser::open(cx);
    VisualTestContext::from_window(browser.handle.into(), cx).set_composites_visual_effects(true);
    VisualTestContext::from_window(browser.handle.into(), cx).composite_mac_glass(true);
    crate::look::note_liquid_glass_available(true);
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: settings.set("glassTintAmount", 0.5),
            from_sync: false,
        },
    );
    browser.redraw(cx);
    browser
}

fn pin_two_tiles(browser: &Browser, cx: &mut TestAppContext) {
    let a = browser.new_tab(cx, "https://a.example/");
    let b = browser.new_tab(cx, "https://b.example/");
    browser.act(
        cx,
        Action::PinTabs {
            tabs: vec![a, b],
            pin: Some(ardia_state::model::TabPin::TILE),
        },
    );
    browser.redraw(cx);
    browser.settle_rows(cx);
}

fn inside(scaled: Bounds<ScaledPixels>, scale: f32, area: Bounds<Pixels>) -> bool {
    let (x, y) = (scaled.origin.x.0 / scale, scaled.origin.y.0 / scale);
    let (w, h) = (scaled.size.width.0 / scale, scaled.size.height.0 / scale);
    x >= f32::from(area.origin.x) - 1.0
        && y >= f32::from(area.origin.y) - 1.0
        && x + w <= f32::from(area.origin.x + area.size.width) + 1.0
        && y + h <= f32::from(area.origin.y + area.size.height) + 1.0
}

fn glass_in(browser: &Browser, cx: &mut TestAppContext, area: Bounds<Pixels>) -> Glass {
    cx.update_window(browser.handle.into(), |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        let scale = window.scale_factor();
        let scene = window.rendered_scene();
        Glass {
            native: scene
                .liquid_glass_regions
                .iter()
                .filter(|region| inside(region.bounds, scale, area))
                .count(),
            frost: scene
                .paths
                .iter()
                .filter(|path| {
                    inside(
                        *gpui::Primitive::from((*path).clone()).bounds(),
                        scale,
                        area,
                    )
                })
                .count(),
        }
    })
    .expect("the window is open")
}

fn tiles(browser: &Browser, cx: &mut TestAppContext, panel: &'static str) -> Glass {
    let area = browser.bounds(cx, panel).expect("the sidebar");
    let tiles = Bounds {
        size: gpui::size(area.size.width, Pixels::from(140.0)),
        ..area
    };
    glass_in(browser, cx, tiles)
}

#[gpui::test]
fn pinned_tiles_on_the_hover_sidebar_are_the_same_native_glass_as_when_docked(
    cx: &mut TestAppContext,
) {
    let browser = open(cx, SettingsPatch::new());
    pin_two_tiles(&browser, cx);
    let docked = tiles(&browser, cx, "sidebar");
    assert_eq!(docked.native, 2, "{docked:?}");
    assert_eq!(docked.frost, 0, "{docked:?}");

    browser.keys(cx, "cmd-s");
    browser
        .handle
        .update(cx, |view, _, _| view.dock.snap(0.0))
        .expect("open");
    browser.redraw(cx);
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(crate::msg::Msg::EdgeHover(true), window, cx);
            view.peek.snap(1.0);
        })
        .expect("open");
    browser.redraw(cx);
    let peek = tiles(&browser, cx, "peek-sidebar");
    assert_eq!(
        peek.native, 2,
        "the hover sidebar's tiles stay native glass over its material: {peek:?}"
    );
    assert_eq!(
        peek.frost, 0,
        "no painted frost stands in for them: {peek:?}"
    );
}

fn settle(browser: &Browser, cx: &mut TestAppContext) {
    for _ in 0..30 {
        std::thread::sleep(FRAME);
        cx.executor().advance_clock(FRAME);
        cx.run_until_parked();
        browser.redraw(cx);
    }
}

fn chips_rest_on_the_card(
    browser: &Browser,
    cx: &mut TestAppContext,
    card: &'static str,
    label: &str,
) {
    let panel = browser
        .bounds(cx, card)
        .unwrap_or_else(|| panic!("{label}: the {card} is shown"));
    let chip = browser
        .bounds(cx, "command-add")
        .expect("the Open a tab chip");
    cx.update_window(browser.handle.into(), |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        let scale = window.scale_factor();
        let scene = window.rendered_scene();
        let card = scene
            .quads
            .iter()
            .filter(|quad| inside(quad.bounds, scale, panel))
            .filter(|quad| {
                (quad.bounds.size.width.0 / scale - f32::from(panel.size.width)).abs() <= 1.0
            })
            .find_map(|quad| quad.background.as_solid().filter(|fill| fill.a >= 1.0))
            .map(Rgba::from)
            .unwrap_or_else(|| panic!("{label}: the card is an opaque fill"));
        let chips = scene
            .liquid_glass_regions
            .iter()
            .filter(|region| inside(region.bounds, scale, chip))
            .collect::<Vec<_>>();
        assert!(!chips.is_empty(), "{label}: the chip is native glass");
        for region in chips {
            let (beneath, _) = scene
                .paint_beneath(region.order, region.visible_bounds())
                .unwrap_or_else(|| panic!("{label}: the chip glass sits on the card"));
            assert!(
                (beneath.r - card.r).abs() < 2e-3
                    && (beneath.g - card.g).abs() < 2e-3
                    && (beneath.b - card.b).abs() < 2e-3,
                "{label}: the chip's glass reads the card {card:?}, not {beneath:?}"
            );
        }
    })
    .expect("the window is open");
}

fn horizontal(browser: &Browser, cx: &mut TestAppContext) {
    browser.act(
        cx,
        Action::SetTabLayout {
            window: Some(browser.window.clone()),
            layout: ardia_state::model::TabLayout::Top,
        },
    );
    browser.redraw(cx);
}

#[gpui::test]
fn the_command_bar_chips_rest_on_the_card_in_every_layout(cx: &mut TestAppContext) {
    for (minimal, top, keys) in [
        (false, false, "cmd-t"),
        (false, false, "cmd-l"),
        (true, false, "cmd-l"),
        (true, true, "cmd-l"),
        (true, true, "cmd-t"),
        (false, true, "cmd-t"),
    ] {
        let label = format!("minimal {minimal} horizontal {top} {keys}");
        let browser = open(cx, SettingsPatch::new().set("minimalismMode", minimal));
        if top {
            horizontal(&browser, cx);
        }
        browser.new_tab(cx, "https://news.example/story");
        browser.keys(cx, keys);
        settle(&browser, cx);
        chips_rest_on_the_card(&browser, cx, "command-panel", &label);
    }
}

#[gpui::test]
fn the_new_tab_hero_chips_rest_on_its_card(cx: &mut TestAppContext) {
    for top in [false, true] {
        let browser = open(cx, SettingsPatch::new());
        if top {
            horizontal(&browser, cx);
        }
        let outcome = browser
            .host
            .store()
            .dispatch(Action::NewTab {
                window: browser.window.clone(),
                tab: ardia_state::NewTab::default(),
            })
            .expect("a blank tab");
        cx.run_until_parked();
        let tab = outcome.tab.expect("a tab id");
        browser.act(cx, Action::ActivateTab { tab });
        settle(&browser, cx);
        chips_rest_on_the_card(&browser, cx, "ntp-bar", &format!("hero horizontal {top}"));
    }
}

#[gpui::test]
fn command_t_on_a_new_tab_page_draws_one_search_box_with_native_chips(cx: &mut TestAppContext) {
    for top in [false, true] {
        let label = format!("horizontal {top}");
        let browser = open(cx, SettingsPatch::new());
        if top {
            horizontal(&browser, cx);
        }
        browser.keys(cx, "cmd-t");
        settle(&browser, cx);
        assert!(
            browser.view(cx, |view| view.panel.is_hero()),
            "{label}: the hero box takes the typing"
        );
        let hero = browser.bounds(cx, "ntp-bar").expect("the hero box");
        let glass = glass_in(&browser, cx, hero);
        let chips = cx
            .update_window(browser.handle.into(), |_, window, _| {
                let scale = window.scale_factor();
                let scene = window.rendered_scene();
                let mut chips = scene
                    .liquid_glass_regions
                    .iter()
                    .filter(|region| inside(region.bounds, scale, hero))
                    .map(|region| region.bounds)
                    .collect::<Vec<_>>();
                let all = chips.len();
                chips.sort_by(|a, b| a.origin.x.0.total_cmp(&b.origin.x.0));
                chips.dedup();
                (all, chips.len())
            })
            .expect("the window is open");
        assert_eq!(
            chips.0, chips.1,
            "{label}: no chip is drawn twice, once by the hero and once by the box over it"
        );
        assert_eq!(
            glass.frost, 0,
            "{label}: no chip falls back to painted frost"
        );
        chips_rest_on_the_card(&browser, cx, "command-panel", &label);
    }
}

type Frame = (Vec<Bounds<ScaledPixels>>, Vec<Bounds<ScaledPixels>>);

fn drawn_frame(browser: &Browser, cx: &mut TestAppContext, draw: bool) -> (f32, Frame) {
    cx.update_window(browser.handle.into(), |_, window, cx| {
        if draw {
            window.refresh();
            window.draw(cx).clear(cx);
        }
        let scene = window.rendered_scene();
        let knockouts = scene
            .shadows
            .iter()
            .filter_map(|shadow| shadow.knocked_out_box())
            .collect();
        let glass = scene
            .liquid_glass_regions
            .iter()
            .map(|region| region.bounds)
            .collect();
        (window.scale_factor(), (knockouts, glass))
    })
    .expect("the window is open")
}

fn same_box(a: Bounds<ScaledPixels>, scale: f32, chip: Bounds<Pixels>) -> bool {
    let near = |x: f32, y: Pixels| (x / scale - f32::from(y)).abs() <= 0.5;
    near(a.origin.x.0, chip.origin.x)
        && near(a.origin.y.0, chip.origin.y)
        && near(a.size.width.0, chip.size.width)
        && near(a.size.height.0, chip.size.height)
}

fn meets(a: Bounds<ScaledPixels>, scale: f32, chip: Bounds<Pixels>) -> bool {
    let (l, t) = (a.origin.x.0 / scale, a.origin.y.0 / scale);
    let (r, b) = (l + a.size.width.0 / scale, t + a.size.height.0 / scale);
    l < f32::from(chip.origin.x + chip.size.width)
        && r > f32::from(chip.origin.x)
        && t < f32::from(chip.origin.y + chip.size.height)
        && b > f32::from(chip.origin.y)
}

fn new_tab_page_reported(browser: &Browser, cx: &mut TestAppContext) {
    let tab = browser
        .host
        .store()
        .dispatch(Action::NewTab {
            window: browser.window.clone(),
            tab: ardia_state::NewTab::default(),
        })
        .expect("a blank tab")
        .tab
        .expect("a tab id");
    cx.run_until_parked();
    browser.act(cx, Action::ActivateTab { tab: tab.clone() });
    let url = browser
        .state()
        .tab(tab.as_str())
        .map(|tab| tab.url.clone())
        .unwrap_or_default();
    browser.act(
        cx,
        Action::UpdatePage {
            tab,
            update: ardia_state::PageUpdate {
                url: Some(url),
                loading: Some(false),
                ..ardia_state::PageUpdate::default()
            },
        },
    );
    browser.redraw(cx);
}

#[gpui::test]
fn chip_glass_and_its_shadow_cut_out_follow_the_chip_on_every_frame_of_a_sidebar_toggle(
    cx: &mut TestAppContext,
) {
    for (minimal, floating, fresh, key) in [
        (true, false, false, true),
        (false, false, false, true),
        (true, true, true, false),
        (false, true, false, true),
    ] {
        let label = format!("minimal {minimal} floating {floating} new-tab {fresh} key {key}");
        let browser = open(
            cx,
            SettingsPatch::new()
                .set("minimalismMode", minimal)
                .set("autoHideTabs", floating),
        );
        if fresh {
            new_tab_page_reported(&browser, cx);
        } else {
            browser.new_tab(cx, "https://news.example/story");
        }
        browser.keys(cx, "cmd-l");
        if !key {
            VisualTestContext::from_window(browser.handle.into(), cx).deactivate_window();
        }
        settle(&browser, cx);
        browser.keys(cx, "cmd-s");
        let mut checked = 0;
        let mut moved = 0;
        let mut last = None;
        for step in 0..40 {
            crate::sidebar::motion_clock::advance(FRAME);
            std::thread::sleep(FRAME);
            cx.executor().advance_clock(FRAME);
            cx.run_until_parked();
            let (scale, frame) = drawn_frame(&browser, cx, true);
            let chips = ["command-add", "command-go"].map(|chip| {
                let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
                (chip, visual.debug_bounds(chip))
            });
            let (_, again) = drawn_frame(&browser, cx, false);
            assert_eq!(frame, again, "{label}: no frame is drawn between the reads");
            for (chip, bounds) in chips {
                let Some(bounds) = bounds else { continue };
                if chip == "command-add" {
                    if last.is_some_and(|was: Bounds<Pixels>| was != bounds) {
                        moved += 1;
                    }
                    last = Some(bounds);
                }
                for cut in frame
                    .0
                    .iter()
                    .chain(&frame.1)
                    .filter(|b| meets(**b, scale, bounds))
                {
                    assert!(
                        same_box(*cut, scale, bounds),
                        "{label} step {step}: {chip} at {bounds:?} has glass or a cut-out at {cut:?}"
                    );
                    checked += 1;
                }
            }
        }
        assert!(checked > 0, "{label}: the chips were checked");
        eprintln!("{label}: {checked} boxes checked, the chip moved on {moved} frames");
    }
}
