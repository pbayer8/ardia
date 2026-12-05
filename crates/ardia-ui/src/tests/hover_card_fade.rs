use std::time::Duration;

use gpui::{
    AppContext as _, Bounds, Modifiers, Pixels, ScaledPixels, TestAppContext, VisualTestContext,
    point, px,
};

use super::support::Browser;
use super::support::MacGlass;

#[derive(Debug)]
struct CardPaint {
    group_alpha: Option<f32>,
    plate_fill: Option<f32>,
    groups: usize,
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1.0
}

fn same_frame(scaled: Bounds<ScaledPixels>, scale: f32, card: Bounds<Pixels>) -> bool {
    near(scaled.origin.x.0 / scale, f32::from(card.origin.x))
        && near(scaled.origin.y.0 / scale, f32::from(card.origin.y))
        && near(scaled.size.width.0 / scale, f32::from(card.size.width))
        && near(scaled.size.height.0 / scale, f32::from(card.size.height))
}

fn encloses(scaled: Bounds<ScaledPixels>, scale: f32, card: Bounds<Pixels>) -> bool {
    scaled.left().0 / scale <= f32::from(card.left()) + 1.0
        && scaled.top().0 / scale <= f32::from(card.top()) + 1.0
        && scaled.right().0 / scale >= f32::from(card.right()) - 1.0
        && scaled.bottom().0 / scale >= f32::from(card.bottom()) - 1.0
}

fn plate_fill(scene: &gpui::Scene, scale: f32, card: Bounds<Pixels>) -> Option<f32> {
    scene
        .quads
        .iter()
        .filter(|quad| same_frame(quad.bounds, scale, card))
        .filter_map(|quad| quad.background.as_solid().map(|fill| fill.a))
        .filter(|alpha| *alpha > 0.0)
        .reduce(f32::max)
}

fn card_paint(browser: &Browser, cx: &mut TestAppContext, card: Bounds<Pixels>) -> CardPaint {
    cx.update_window(browser.handle.into(), |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        let scale = window.scale_factor();
        let scene = window.rendered_scene();
        let groups = scene.groups.len();
        match scene
            .groups
            .iter()
            .find(|group| encloses(group.bounds, scale, card))
        {
            Some(group) => CardPaint {
                group_alpha: Some(group.alpha),
                plate_fill: plate_fill(&group.content.borrow(), scale, card),
                groups,
            },
            None => CardPaint {
                group_alpha: None,
                plate_fill: plate_fill(scene, scale, card),
                groups,
            },
        }
    })
    .expect("the window is open")
}

fn step(cx: &mut TestAppContext, browser: &Browser, millis: u64) {
    cx.executor().advance_clock(Duration::from_millis(millis));
    cx.run_until_parked();
    browser.redraw(cx);
}

fn assert_one_faded_layer(paint: &CardPaint, rest_fill: f32, phase: &str) {
    let alpha = paint
        .group_alpha
        .unwrap_or_else(|| panic!("{phase}: the card fades as one group, got {paint:?}"));
    assert!(
        alpha > 0.02 && alpha < 0.98,
        "{phase}: caught mid-fade, got {paint:?}"
    );
    assert_eq!(
        paint.plate_fill,
        Some(rest_fill),
        "{phase}: the plate inside the group keeps its resting fill"
    );
    assert_eq!(
        paint.groups, 1,
        "{phase}: nothing else in the window is a group"
    );
}

#[gpui::test]
fn the_hover_card_fades_in_and_out_as_one_layer(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let first = browser.new_tab(cx, "https://example.org/");
    browser.new_tab(cx, "https://example.net/");
    browser.settle_rows(cx);
    let row_selector: &'static str =
        Box::leak(format!("tab-row:{}", first.as_str()).into_boxed_str());
    let row = browser.bounds(cx, row_selector).expect("the row");
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(row.center(), None, Modifiers::none());
    visual.run_until_parked();
    visual.simulate_mouse_move(
        row.center() + point(px(2.), px(0.)),
        None,
        Modifiers::none(),
    );
    let mut waited = 0;
    let card = loop {
        visual.executor().advance_clock(Duration::from_millis(10));
        visual.run_until_parked();
        waited += 10;
        if let Some(card) = visual.debug_bounds("tab-hover-card") {
            break card;
        }
        assert!(waited < 2000, "the card shows once the pointer rests");
    };

    step(cx, &browser, 30);
    let fading_in = card_paint(&browser, cx, card);
    step(cx, &browser, 400);
    let rest = card_paint(&browser, cx, card);
    assert_eq!(rest.group_alpha, None, "a resting card costs no group");
    assert_eq!(rest.groups, 0);
    let rest_fill = rest.plate_fill.expect("the resting plate");
    assert_one_faded_layer(&fading_in, rest_fill, "fade in");

    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(
        point(card.right() + px(40.), card.bottom() + px(120.)),
        None,
        Modifiers::none(),
    );
    visual.run_until_parked();
    let mut waited = 0;
    let fading_out = loop {
        step(cx, &browser, 10);
        waited += 10;
        let paint = card_paint(&browser, cx, card);
        if paint.group_alpha.is_some() {
            break paint;
        }
        assert!(waited < 1000, "the card leaves once the pointer is gone");
    };
    assert_one_faded_layer(&fading_out, rest_fill, "fade out");
}

#[derive(Debug)]
struct CardGlass {
    native: Vec<f32>,
    erased_in_group: usize,
    painted_in_group: usize,
}

fn card_glass(browser: &Browser, cx: &mut TestAppContext, card: Bounds<Pixels>) -> CardGlass {
    cx.update_window(browser.handle.into(), |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        let scale = window.scale_factor();
        let scene = window.rendered_scene();
        let on_card = |bounds: Bounds<ScaledPixels>| {
            encloses(card_scaled(card, scale), 1.0, pixel_bounds(bounds))
        };
        let group = scene
            .groups
            .iter()
            .find(|group| encloses(group.bounds, scale, card));
        CardGlass {
            native: scene
                .liquid_glass_regions
                .iter()
                .filter(|region| on_card(region.bounds))
                .map(|region| region.alpha)
                .collect(),
            erased_in_group: group.map_or(0, |group| group.content.borrow().native_views.len()),
            painted_in_group: group.map_or(0, |group| {
                group
                    .content
                    .borrow()
                    .quads
                    .iter()
                    .filter(|quad| on_card(quad.bounds))
                    .count()
            }),
        }
    })
    .expect("the window is open")
}

fn card_scaled(card: Bounds<Pixels>, scale: f32) -> Bounds<ScaledPixels> {
    card.scale(scale)
}

fn pixel_bounds(bounds: Bounds<ScaledPixels>) -> Bounds<Pixels> {
    Bounds {
        origin: point(px(bounds.origin.x.0), px(bounds.origin.y.0)),
        size: gpui::size(px(bounds.size.width.0), px(bounds.size.height.0)),
    }
}

#[gpui::test]
fn the_hover_cards_tiles_are_native_glass_at_rest_and_frost_while_the_card_fades(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open(cx);
    VisualTestContext::from_window(browser.handle.into(), cx).composite_mac_glass(true);
    crate::look::note_liquid_glass_available(true);
    let first = browser.new_tab(cx, "https://example.org/");
    browser.new_tab(cx, "https://example.net/");
    browser.act(
        cx,
        ardia_state::Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new().set("glassTintAmount", 0.5),
            from_sync: false,
        },
    );
    browser.settle_rows(cx);
    let row_selector: &'static str =
        Box::leak(format!("tab-row:{}", first.as_str()).into_boxed_str());
    let row = browser.bounds(cx, row_selector).expect("the row");
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(row.center(), None, Modifiers::none());
    visual.run_until_parked();
    visual.simulate_mouse_move(
        row.center() + point(px(2.), px(0.)),
        None,
        Modifiers::none(),
    );
    let mut waited = 0;
    let card = loop {
        visual.executor().advance_clock(Duration::from_millis(10));
        visual.run_until_parked();
        waited += 10;
        if let Some(card) = visual.debug_bounds("tab-hover-card") {
            break card;
        }
        assert!(waited < 2000, "the card shows once the pointer rests");
    };
    step(cx, &browser, 30);
    let fading = card_glass(&browser, cx, card);
    step(cx, &browser, 400);
    let rest = card_glass(&browser, cx, card);
    let strength = crate::primitives::glass::CONTROL_GLASS_STRENGTH;
    assert!(
        rest.native.len() >= 2,
        "each action tile is native glass: {rest:?}"
    );
    assert!(
        rest.native
            .iter()
            .all(|alpha| (alpha - strength).abs() < 1e-5),
        "{rest:?}"
    );
    assert!(
        fading.native.is_empty(),
        "a tile lifted out of the fading card would refract the page instead of the card: {fading:?}"
    );
    assert_eq!(
        fading.erased_in_group, 0,
        "nothing erases the card fill under a tile mid-fade: {fading:?}"
    );
    assert!(
        fading.painted_in_group > rest.native.len(),
        "the tiles are frost painted inside the card's group: {fading:?}"
    );
}
