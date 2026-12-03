#![cfg(target_os = "macos")]

use std::sync::Arc;

use gpui::{
    AppContext, Context, HeadlessAppContext, Hsla, IntoElement, ParentElement, Render, Styled,
    Window, WindowHandle, div, px, size,
};
use image::RgbaImage;

use ardia_ui::popovers::toast::{COPIED_ICON, NEW_TAB_ICON, toast_icon_frame};
use ardia_ui::popovers::toast_motion::{self, IconMotion};
use ardia_ui::primitives::icons::Icon;
use ardia_ui::primitives::theme_bridge::hsla;

const SIDE: f32 = 40.0;

struct Probe {
    symbol: &'static str,
    fallback: Icon,
    ink: Hsla,
    fill: Hsla,
    motion: Option<(IconMotion, f32)>,
}

impl Render for Probe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().relative().bg(self.fill).child(
            div()
                .absolute()
                .left(px(10.3))
                .top(px(9.6))
                .child(toast_icon_frame(
                    self.symbol.into(),
                    self.fallback,
                    self.ink,
                    self.motion,
                )),
        )
    }
}

struct Stage {
    cx: HeadlessAppContext,
    handle: WindowHandle<Probe>,
}

impl Stage {
    fn open(symbol: &'static str, fallback: Icon, dark: bool, scale: f32) -> Stage {
        ardia_app::symbols::register_icon_symbols();
        assert!(ardia_ui::primitives::symbol_glyphs::has_symbol_renderer());
        let mut cx = HeadlessAppContext::with_platform(
            Arc::new(gpui::NoopTextSystem::new()),
            Arc::new(()),
            gpui_platform::current_headless_renderer,
        );
        let roles = ardia_theme::tokens::roles(dark);
        let handle = cx
            .open_window(size(px(SIDE), px(SIDE)), |_, cx| {
                cx.new(|_| Probe {
                    symbol,
                    fallback,
                    ink: hsla(roles.icon),
                    fill: Hsla {
                        a: 1.0,
                        ..hsla(roles.toast_fill)
                    },
                    motion: None,
                })
            })
            .expect("a probe window");
        cx.simulate_window_scale_factor_change(handle.into(), scale);
        Stage { cx, handle }
    }

    fn at(&mut self, motion: Option<(IconMotion, f32)>) -> RgbaImage {
        self.cx
            .update_window(self.handle.into(), |view, window, cx| {
                let probe = view.downcast::<Probe>().expect("the probe");
                probe.update(cx, |probe, _| probe.motion = motion);
                window.refresh();
            })
            .expect("the probe is open");
        self.cx.run_until_parked();
        self.cx
            .capture_screenshot(self.handle.into())
            .expect("an offscreen render")
    }
}

fn differs(a: &RgbaImage, b: &RgbaImage) -> (u8, usize) {
    assert_eq!(a.dimensions(), b.dimensions());
    a.pixels()
        .zip(b.pixels())
        .fold((0, 0), |(worst, count), (pa, pb)| {
            let gap =
                pa.0.iter()
                    .zip(pb.0.iter())
                    .map(|(x, y)| x.abs_diff(*y))
                    .max()
                    .unwrap_or(0);
            (worst.max(gap), count + usize::from(gap > 2))
        })
}

fn keep(name: &str, image: &RgbaImage) {
    let Some(dir) = std::env::var_os("ARDIA_TOAST_ICON_SHOTS") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("the shots folder");
    image
        .save(dir.join(format!("{name}.png")))
        .expect("the png is written");
}

fn last_moving_age(motion: IconMotion, from: f32, handed: impl Fn(f32) -> bool) -> f32 {
    let mut age = from;
    let mut last = None;
    while age < motion.settled_ms() {
        if !handed(age) {
            last = Some(age);
        }
        age += 0.25;
    }
    last.expect("a moving frame")
}

fn ink_pixels(a: &RgbaImage, b: &RgbaImage) -> usize {
    a.pixels()
        .zip(b.pixels())
        .filter(|(pa, pb)| {
            pa.0.iter()
                .zip(pb.0.iter())
                .any(|(x, y)| x.abs_diff(*y) > 2)
        })
        .count()
}

fn handoff(symbol: &'static str, fallback: Icon, motion: IconMotion, handed: impl Fn(f32) -> bool) {
    let from = match motion {
        IconMotion::Copied => toast_motion::COPIED_CHECK_AT,
        IconMotion::NewTab => toast_motion::NEW_TAB_BADGE_AT,
    };
    let before = last_moving_age(motion, from, &handed);
    for dark in [false, true] {
        for scale in [1.0, 2.0] {
            let tag = format!(
                "{}-{}-{}x",
                match motion {
                    IconMotion::Copied => "copied",
                    IconMotion::NewTab => "new-tab",
                },
                if dark { "dark" } else { "light" },
                scale as u32
            );
            let mut stage = Stage::open(symbol, fallback, dark, scale);
            let resting = stage.at(None);
            let empty = stage.at(Some((motion, 0.0)));
            assert!(
                ink_pixels(&resting, &empty) > 20,
                "{tag}: the glyph rendered"
            );
            let last = stage.at(Some((motion, before)));
            let settled = stage.at(Some((motion, motion.settled_ms())));
            keep(&format!("{tag}-static"), &resting);
            keep(&format!("{tag}-last-moving"), &last);
            let (worst, count) = differs(&last, &resting);
            assert!(
                worst <= 3 && count == 0,
                "{tag}: the last moving frame at {before} ms is the resting glyph (worst {worst}, {count} px)"
            );
            assert_eq!(
                differs(&settled, &resting),
                (0, 0),
                "{tag}: settled is the resting glyph"
            );
            let mut age = 0.0;
            let mut frame = 0;
            let filming = std::env::var_os("ARDIA_TOAST_ICON_SHOTS").is_some();
            while filming && age <= motion.settled_ms() + 20.0 {
                keep(
                    &format!("{tag}-film-{frame:03}"),
                    &stage.at(Some((motion, age))),
                );
                age += 1000.0 / 60.0;
                frame += 1;
            }
        }
    }
}

#[test]
fn the_copied_icon_hands_off_to_its_resting_glyph_without_a_jump() {
    handoff(
        COPIED_ICON,
        Icon::CheckCircleFill,
        IconMotion::Copied,
        |age| toast_motion::copied_frame(age).check >= 1.0,
    );
}

#[test]
fn the_new_tab_icon_hands_off_to_its_resting_glyph_without_a_jump() {
    handoff(
        NEW_TAB_ICON,
        Icon::PlusSquareOnSquare,
        IconMotion::NewTab,
        |age| toast_motion::new_tab_frame(age).badge >= 1.0,
    );
}

const PROBE_AT: (f32, f32) = (10.3, 9.6);

fn in_ring(regions: &[toast_motion::Region], scale: f32, x: u32, y: u32) -> bool {
    let edge = |value: f32| (value * scale).round() as i64;
    let (x, y) = (i64::from(x), i64::from(y));
    regions.iter().any(|region| {
        let region = region.snapped(1.0);
        edge(PROBE_AT.0 + region.x) <= x
            && x < edge(PROBE_AT.0 + region.x + region.w)
            && edge(PROBE_AT.1 + region.y) <= y
            && y < edge(PROBE_AT.1 + region.y + region.h)
    })
}

#[test]
fn the_new_tab_outline_is_exactly_the_resting_glyphs_own_pixels() {
    let ring = toast_motion::NewTabRegions::new(15.0, 20.0).outline(1.0);
    for dark in [false, true] {
        for scale in [1.0, 2.0] {
            let mut stage = Stage::open(NEW_TAB_ICON, Icon::PlusSquareOnSquare, dark, scale);
            let resting = stage.at(None);
            let empty = stage.at(Some((IconMotion::NewTab, 0.0)));
            let drawn = stage.at(Some((
                IconMotion::NewTab,
                toast_motion::NEW_TAB_OUTLINE_AT + toast_motion::NEW_TAB_OUTLINE_MS,
            )));
            let close = |a: &image::Rgba<u8>, b: &image::Rgba<u8>| {
                a.0.iter().zip(b.0.iter()).all(|(x, y)| x.abs_diff(*y) <= 2)
            };
            let mut wrong = Vec::new();
            for (x, y, d) in drawn.enumerate_pixels() {
                let expected = if in_ring(&ring, scale, x, y) {
                    resting.get_pixel(x, y)
                } else {
                    empty.get_pixel(x, y)
                };
                if !close(d, expected) {
                    wrong.push((x, y));
                }
            }
            assert!(
                wrong.is_empty(),
                "{scale}x dark={dark}: the drawn outline is the glyph's ring and nothing else, off at {wrong:?}"
            );
            assert!(
                ink_pixels(&drawn, &empty) * 3 < ink_pixels(&resting, &empty) * 2,
                "{scale}x: the plus and the back square are still to come"
            );
        }
    }
}
