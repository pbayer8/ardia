use std::collections::HashSet;

use ardia_state::Action;
use ardia_state::settings::SettingsPatch;
use gpui::{AppContext as _, Bounds, Pixels, TestAppContext, VisualTestContext};

use super::support::Browser;
use super::support::MacGlass;

#[derive(Debug)]
struct Material {
    glass: Vec<(f32, Vec<f32>)>,
    opacity: f32,
    paths: usize,
    fill: bool,
    composited: Vec<f32>,
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1.0
}

fn same_frame(scaled: Bounds<gpui::ScaledPixels>, scale: f32, panel: Bounds<Pixels>) -> bool {
    near(scaled.origin.x.0 / scale, f32::from(panel.origin.x))
        && near(scaled.origin.y.0 / scale, f32::from(panel.origin.y))
        && near(scaled.size.width.0 / scale, f32::from(panel.size.width))
        && near(scaled.size.height.0 / scale, f32::from(panel.size.height))
}

fn peek_at(browser: &Browser, cx: &mut TestAppContext, shown: f32) -> Material {
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(crate::msg::Msg::EdgeHover(true), window, cx);
            view.peek.snap(shown);
        })
        .expect("open");
    browser.redraw(cx);
    let panel = browser
        .bounds(cx, "peek-sidebar")
        .expect("the hover sidebar");
    let fill = browser.bounds(cx, "peek-sidebar-fill").is_some();
    cx.update_window(browser.handle.into(), |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        let scale = window.scale_factor();
        let scene = window.rendered_scene();
        let attached: HashSet<_> = scene.attached_native_views().map(|view| view.id).collect();
        let composited = scene.composited_groups();
        let glass = scene
            .visual_effect_regions
            .iter()
            .filter(|region| same_frame(region.bounds, scale, panel))
            .map(|region| {
                let grouped = composited
                    .iter()
                    .find(|group| group.effects.contains(&region.id));
                let cutouts = match grouped {
                    Some(group) => scene.groups[group.index]
                        .content
                        .borrow()
                        .native_views
                        .iter()
                        .filter(|view| !attached.contains(&view.id))
                        .map(|view| view.opacity * group.alpha)
                        .collect(),
                    None => scene
                        .native_views
                        .iter()
                        .filter(|view| !attached.contains(&view.id) && view.order == region.order)
                        .map(|view| view.opacity)
                        .collect(),
                };
                (region.alpha, cutouts)
            })
            .collect();
        let border = |quads: &[gpui::Quad], alpha: f32| {
            quads
                .iter()
                .filter(|quad| {
                    same_frame(quad.bounds, scale, panel) && quad.border_widths.left.0 > 0.0
                })
                .map(|quad| quad.border_color.a * alpha)
                .fold(0.0, f32::max)
        };
        let opacity = scene
            .groups
            .iter()
            .map(|group| border(&group.content.borrow().quads, group.alpha))
            .fold(border(&scene.quads, 1.0), f32::max);
        let paths = scene.paths.len()
            + scene
                .groups
                .iter()
                .map(|group| group.content.borrow().paths.len())
                .sum::<usize>();
        Material {
            glass,
            opacity,
            paths,
            fill,
            composited: composited.iter().map(|group| group.alpha).collect(),
        }
    })
    .expect("the window is open")
}

#[gpui::test]
fn the_hover_sidebar_fades_as_native_glass_and_rests_on_it(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    VisualTestContext::from_window(browser.handle.into(), cx).set_composites_visual_effects(true);
    VisualTestContext::from_window(browser.handle.into(), cx).composite_mac_glass(true);
    crate::look::note_liquid_glass_available(true);
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: SettingsPatch::new().set("glassTintAmount", 0.5),
            from_sync: false,
        },
    );
    browser.keys(cx, "cmd-s");
    browser
        .handle
        .update(cx, |view, _, _| view.dock.snap(0.0))
        .expect("open");
    browser.redraw(cx);

    let rest = peek_at(&browser, cx, 1.0);
    let [(own, rest_cutouts)] = rest.glass.as_slice() else {
        panic!("the panel at rest shows one native glass region: {rest:?}");
    };
    assert!(!rest.fill, "{rest:?}");
    assert!(
        rest.composited.is_empty(),
        "a panel at rest needs no layer of its own: {rest:?}"
    );
    assert!(rest.opacity > 0.0, "{rest:?}");
    assert!(
        !rest_cutouts.is_empty() && rest_cutouts.iter().all(|cut| (cut - own).abs() < 1e-4),
        "{rest:?}"
    );

    for shown in [0.05, 0.2, 0.6, 0.95, 0.998] {
        let frame = peek_at(&browser, cx, shown);
        assert!(
            !frame.fill,
            "a fading panel at {shown} paints no fill: {frame:?}"
        );
        let [(alpha, cutouts)] = frame.glass.as_slice() else {
            panic!("a fading panel at {shown} stays one native glass region: {frame:?}");
        };
        let opacity = frame.opacity / rest.opacity;
        assert!(
            opacity > 0.0 && opacity < 1.0 - 1e-4,
            "the panel at {shown} is fading: {frame:?}"
        );
        assert!(
            matches!(frame.composited.as_slice(), [group] if (group - opacity).abs() < 1e-3),
            "the fading panel at {shown} composites its glass and rows as one layer: {frame:?}"
        );
        assert!(
            (alpha - own * opacity).abs() < 1e-3,
            "the glass at {shown} fades with its panel: alpha {alpha}, own {own}, opacity {opacity}"
        );
        assert!(
            !cutouts.is_empty() && cutouts.iter().all(|cut| (cut - alpha).abs() < 1e-4),
            "its cutouts erase only the glass's share at {shown}: {frame:?}"
        );
        assert!(
            frame.paths <= rest.paths,
            "no frost is painted over the panel at {shown}: {frame:?}"
        );
    }
}
