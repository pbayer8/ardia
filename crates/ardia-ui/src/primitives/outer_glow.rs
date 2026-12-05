use gpui::{
    AnyElement, Bounds, BoxShadow, ContentMask, Corners, IntoElement, Pixels, Styled, Window,
    canvas, point, px, size,
};

pub const MAX_CORNER_BANDS: usize = 64;
const MAX_KNOCKOUT_OFFSET: f32 = 511.0;

pub fn outer_glow(radius: Pixels, shadows: Vec<BoxShadow>) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| paint_outer_glow(window, bounds, radius, &shadows),
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
    .into_any_element()
}

fn supports_native_knockout(shadows: &[BoxShadow], scale_factor: f32) -> bool {
    if !(cfg!(target_os = "macos") || cfg!(test)) {
        return false;
    }
    if !scale_factor.is_finite() || scale_factor <= 0.0 {
        return false;
    }
    shadows.iter().all(|s| {
        s.inset
            || (s.spread_radius == Pixels::ZERO
                && (f32::from(s.offset.x) * scale_factor).abs() <= MAX_KNOCKOUT_OFFSET
                && (f32::from(s.offset.y) * scale_factor).abs() <= MAX_KNOCKOUT_OFFSET)
    })
}

pub fn paint_outer_glow(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    radius: Pixels,
    shadows: &[BoxShadow],
) {
    if supports_native_knockout(shadows, window.scale_factor()) {
        let raw_radius = f32::from(radius);
        let safe_radius = px(if raw_radius.is_finite() {
            raw_radius.max(0.0)
        } else {
            0.0
        });
        let corner_radii = Corners::all(safe_radius).clamp_radii_for_quad_size(bounds.size);
        window.paint_drop_shadows_outside(bounds, corner_radii, shadows);
        return;
    }
    let outset = shadows
        .iter()
        .filter(|s| !s.inset)
        .map(|s| {
            f32::from(s.blur_radius) * 3.0
                + f32::from(s.spread_radius).abs()
                + f32::from(s.offset.x).abs()
                + f32::from(s.offset.y).abs()
                + 4.0
        })
        .fold(0.0_f32, f32::max);
    if outset <= 0.0 {
        return;
    }
    let bands = corner_bands(f32::from(radius), window.scale_factor());
    for region in outside_regions(bounds, f32::from(radius), outset, bands) {
        window.with_content_mask(Some(ContentMask { bounds: region }), |window| {
            window.paint_drop_shadows(bounds, Corners::all(radius), shadows);
        });
    }
}

pub fn corner_bands(radius: f32, scale_factor: f32) -> usize {
    if !radius.is_finite() || !scale_factor.is_finite() || radius <= 0.0 || scale_factor <= 0.0 {
        return 0;
    }
    ((radius * scale_factor).ceil() as usize).clamp(1, MAX_CORNER_BANDS)
}

pub fn outside_regions(
    bounds: Bounds<Pixels>,
    radius: f32,
    outset: f32,
    bands: usize,
) -> Vec<Bounds<Pixels>> {
    let left = f32::from(bounds.origin.x);
    let top = f32::from(bounds.origin.y);
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    if !(width > 0.0 && height > 0.0 && outset > 0.0) {
        return Vec::new();
    }
    let right = left + width;
    let bottom = top + height;
    let r = radius.clamp(0.0, width.min(height) / 2.0);
    let rect = |x0: f32, y0: f32, x1: f32, y1: f32| {
        Bounds::new(point(px(x0), px(y0)), size(px(x1 - x0), px(y1 - y0)))
    };
    let mut regions = vec![
        rect(left - outset, top - outset, right + outset, top),
        rect(left - outset, bottom, right + outset, bottom + outset),
        rect(left - outset, top, left, bottom),
        rect(right, top, right + outset, bottom),
    ];
    if r <= 0.0 || bands == 0 {
        return regions;
    }
    let band = r / bands as f32;
    for k in 0..bands {
        let near = k as f32 * band;
        let far = near + band;
        let rise = r - far;
        let notch = r - (r * r - rise * rise).max(0.0).sqrt();
        if notch <= 0.0 {
            continue;
        }
        regions.push(rect(left, top + near, left + notch, top + far));
        regions.push(rect(right - notch, top + near, right, top + far));
        regions.push(rect(left, bottom - far, left + notch, bottom - near));
        regions.push(rect(right - notch, bottom - far, right, bottom - near));
    }
    regions
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inside_rounded(x: f32, y: f32, b: (f32, f32, f32, f32), r: f32) -> bool {
        let (l, t, w, h) = b;
        if x <= l || y <= t || x >= l + w || y >= t + h {
            return false;
        }
        let cx = x.clamp(l + r, l + w - r);
        let cy = y.clamp(t + r, t + h - r);
        (x - cx).powi(2) + (y - cy).powi(2) < r * r
    }

    fn covered(regions: &[Bounds<Pixels>], x: f32, y: f32) -> bool {
        regions.iter().any(|b| {
            let x0 = f32::from(b.origin.x);
            let y0 = f32::from(b.origin.y);
            x > x0
                && y > y0
                && x < x0 + f32::from(b.size.width)
                && y < y0 + f32::from(b.size.height)
        })
    }

    #[test]
    fn the_glow_never_lights_the_row_it_surrounds_and_reaches_all_around_it() {
        let shape = (9.0, 100.0, 222.0, 34.0);
        let bounds = Bounds::new(point(px(9.0), px(100.0)), size(px(222.0), px(34.0)));
        let regions = outside_regions(bounds, 10.0, 49.0, corner_bands(10.0, 2.0));
        let mut step = 0;
        for yi in 0..400 {
            for xi in 0..700 {
                let x = -40.0 + xi as f32 * 0.5 + 0.13;
                let y = 50.0 + yi as f32 * 0.35 + 0.07;
                let inside = inside_rounded(x, y, shape, 10.0);
                let lit = covered(&regions, x, y);
                assert!(!(inside && lit), "lit inside the row at {x},{y}");
                step += 1;
            }
        }
        assert!(step > 0);
        for (x, y) in [(0.0, 117.0), (240.0, 117.0), (100.0, 90.0), (100.0, 140.0)] {
            assert!(covered(&regions, x, y), "dark outside the row at {x},{y}");
        }
        assert!(
            covered(&regions, 9.6, 100.6),
            "the corner outside the curve still glows"
        );
    }

    #[test]
    fn a_square_or_empty_shape_needs_no_corner_bands() {
        let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(10.0), px(10.0)));
        assert_eq!(outside_regions(bounds, 0.0, 5.0, 8).len(), 4);
        let empty = Bounds::new(point(px(0.0), px(0.0)), size(px(0.0), px(10.0)));
        assert!(outside_regions(empty, 4.0, 5.0, 8).is_empty());
        assert_eq!(corner_bands(f32::NAN, 2.0), 0);
        assert_eq!(corner_bands(10.0, 2.0), 20);
        assert_eq!(corner_bands(1000.0, 2.0), MAX_CORNER_BANDS);
    }

    struct GlowHarness {
        radius: Pixels,
        shadows: Vec<BoxShadow>,
    }

    impl gpui::Render for GlowHarness {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            use gpui::ParentElement;
            gpui::div().size(px(300.0)).child(
                gpui::div()
                    .relative()
                    .left(px(9.0))
                    .top(px(100.0))
                    .w(px(222.0))
                    .h(px(34.0))
                    .child(outer_glow(self.radius, self.shadows.clone())),
            )
        }
    }

    #[gpui::test]
    fn native_knockout_emits_one_shadow_primitive_per_box_shadow(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;
        let glow = BoxShadow {
            color: gpui::white().opacity(0.15),
            offset: point(px(0.0), px(0.5)),
            blur_radius: px(15.0),
            spread_radius: px(0.0),
            inset: false,
        };
        let handle = cx.add_window(|_, _| GlowHarness {
            radius: px(10.0),
            shadows: vec![glow],
        });
        cx.update_window(handle.into(), |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
            let scale = window.scale_factor();
            let shadows = &window.rendered_scene().shadows;
            assert_eq!(shadows.len(), 1);
            let hole = shadows[0]
                .knocked_out_box()
                .expect("native outside-only knockout");
            assert!((hole.origin.x.0 - 9.0 * scale).abs() < 1e-3);
            assert!((hole.origin.y.0 - 100.0 * scale).abs() < 1e-3);
            assert!((hole.size.width.0 - 222.0 * scale).abs() < 1e-3);
            assert!((hole.size.height.0 - 34.0 * scale).abs() < 1e-3);
            assert_eq!(
                shadows[0].shape_corner_radii,
                Corners::all(px(10.0)).scale(scale)
            );
        })
        .unwrap();
    }

    #[gpui::test]
    fn spread_shadow_falls_back_to_outside_regions(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;
        let spread = BoxShadow {
            color: gpui::white().opacity(0.15),
            offset: point(px(0.0), px(0.5)),
            blur_radius: px(15.0),
            spread_radius: px(2.0),
            inset: false,
        };
        let handle = cx.add_window(|_, _| GlowHarness {
            radius: px(10.0),
            shadows: vec![spread],
        });
        cx.update_window(handle.into(), |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
            let shadows = &window.rendered_scene().shadows;
            assert!(shadows.len() > 4);
            assert!(shadows.iter().all(|s| s.knocked_out_box().is_none()));
        })
        .unwrap();
    }
}
