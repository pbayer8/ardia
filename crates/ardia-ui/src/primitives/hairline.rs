use gpui::{
    AnyElement, BorderStyle, Bounds, Corners, Edges, Hsla, IntoElement, PathBuilder, Pixels, Rgba,
    Styled, canvas, linear_color_stop, linear_gradient, point, px, quad, size, transparent_black,
};

pub const MAX_HAIRLINE_BANDS: usize = 256;
const ARC_KAPPA: f32 = 0.552_284_8;

pub fn gradient_hairline(top: Hsla, bottom: Hsla, width: Pixels, radius: Pixels) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            paint_gradient_hairline(bounds, top, bottom, width, radius, window);
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
    .into_any_element()
}

fn paint_gradient_hairline(
    bounds: Bounds<Pixels>,
    top: Hsla,
    bottom: Hsla,
    width: Pixels,
    radius: Pixels,
    window: &mut gpui::Window,
) {
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    let stroke = f32::from(width);
    if !(w.is_finite() && h.is_finite() && stroke.is_finite() && w > 0.0 && h > 0.0 && stroke > 0.0)
    {
        return;
    }
    let fill = linear_gradient(
        180.,
        linear_color_stop(top, 0.),
        linear_color_stop(bottom, 1.),
    );
    if stroke * 2.0 >= w || stroke * 2.0 >= h {
        let radii = Corners::all(radius.max(Pixels::ZERO)).clamp_radii_for_quad_size(bounds.size);
        window.paint_quad(quad(
            bounds,
            radii,
            fill,
            Edges::default(),
            transparent_black(),
            BorderStyle::Solid,
        ));
        return;
    }
    let inset = width / 2.;
    let inner = Bounds::new(
        point(bounds.origin.x + inset, bounds.origin.y + inset),
        size(bounds.size.width - width, bounds.size.height - width),
    );
    let outer_radius = radius
        .max(Pixels::ZERO)
        .min(bounds.size.width / 2.)
        .min(bounds.size.height / 2.);
    let corner = (outer_radius - inset).max(Pixels::ZERO);
    let mut path = PathBuilder::stroke(width);
    rounded_rect(&mut path, inner, corner);
    if let Ok(path) = path.build() {
        window.paint_path(path, fill);
    }
}

fn rounded_rect(path: &mut PathBuilder, bounds: Bounds<Pixels>, radius: Pixels) {
    let r = radius
        .max(Pixels::ZERO)
        .min(bounds.size.width / 2.)
        .min(bounds.size.height / 2.);
    let (left, top) = (bounds.origin.x, bounds.origin.y);
    let (right, bottom) = (left + bounds.size.width, top + bounds.size.height);
    if r <= Pixels::ZERO {
        path.move_to(point(left, top));
        path.line_to(point(right, top));
        path.line_to(point(right, bottom));
        path.line_to(point(left, bottom));
        path.close();
        return;
    }
    let k = r * ARC_KAPPA;
    path.move_to(point(left + r, top));
    path.line_to(point(right - r, top));
    path.cubic_bezier_to(
        point(right, top + r),
        point(right - r + k, top),
        point(right, top + r - k),
    );
    path.line_to(point(right, bottom - r));
    path.cubic_bezier_to(
        point(right - r, bottom),
        point(right, bottom - r + k),
        point(right - r + k, bottom),
    );
    path.line_to(point(left + r, bottom));
    path.cubic_bezier_to(
        point(left, bottom - r),
        point(left + r - k, bottom),
        point(left, bottom - r + k),
    );
    path.line_to(point(left, top + r));
    path.cubic_bezier_to(
        point(left + r, top),
        point(left, top + r - k),
        point(left + r - k, top),
    );
    path.close();
}

pub fn hairline_bands(height: f32, scale_factor: f32) -> usize {
    if !(height.is_finite() && scale_factor.is_finite() && height > 0.0 && scale_factor > 0.0) {
        return 0;
    }
    ((height * scale_factor).ceil() as usize).clamp(1, MAX_HAIRLINE_BANDS)
}

pub fn mix(top: Hsla, bottom: Hsla, t: f32) -> Hsla {
    let t = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let a = Rgba::from(top);
    let b = Rgba::from(bottom);
    let lerp = |x: f32, y: f32| x + (y - x) * t;
    Hsla::from(Rgba {
        r: lerp(a.r, b.r),
        g: lerp(a.g, b.g),
        b: lerp(a.b, b.b),
        a: lerp(a.a, b.a),
    })
}

pub fn hairline_strips(
    bounds: Bounds<Pixels>,
    top: Hsla,
    bottom: Hsla,
    bands: usize,
) -> Vec<(Bounds<Pixels>, Hsla)> {
    let left = f32::from(bounds.origin.x) - 1.0;
    let width = f32::from(bounds.size.width) + 2.0;
    let y = f32::from(bounds.origin.y);
    let height = f32::from(bounds.size.height);
    if bands == 0 || height.is_nan() || height <= 0.0 {
        return Vec::new();
    }
    let step = height / bands as f32;
    (0..bands)
        .map(|i| {
            let y0 = y + i as f32 * step;
            let t = (i as f32 + 0.5) / bands as f32;
            (
                Bounds::new(point(px(left), px(y0)), size(px(width), px(step))),
                mix(top, bottom, t),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hairline_runs_from_its_top_colour_to_its_bottom_colour_down_the_row() {
        let white = Hsla::from(Rgba {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 0.98,
        });
        let black = Hsla::from(Rgba {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.06,
        });
        let bounds = Bounds::new(point(px(9.0), px(100.0)), size(px(200.0), px(34.0)));
        let strips = hairline_strips(bounds, white, black, hairline_bands(34.0, 2.0));
        assert_eq!(strips.len(), 68);
        let first = Rgba::from(strips[0].1);
        let last = Rgba::from(strips[67].1);
        assert!(first.r > 0.99 && (first.a - 0.973).abs() < 0.01);
        assert!(last.r < 0.01 && (last.a - 0.067).abs() < 0.01);
        let covered: f32 = strips.iter().map(|(b, _)| f32::from(b.size.height)).sum();
        assert!((covered - 34.0).abs() < 0.001);
        assert!(f32::from(strips[0].0.origin.x) < 9.0);
    }

    #[test]
    fn a_broken_size_draws_nothing() {
        assert_eq!(hairline_bands(f32::NAN, 2.0), 0);
        assert_eq!(hairline_bands(34.0, 0.0), 0);
        assert_eq!(hairline_bands(5000.0, 2.0), MAX_HAIRLINE_BANDS);
        let empty = Bounds::new(point(px(0.0), px(0.0)), size(px(10.0), px(0.0)));
        assert!(hairline_strips(empty, Hsla::white(), Hsla::black(), 4).is_empty());
    }

    struct HairlineBox {
        width: f32,
        height: f32,
        stroke: f32,
        radius: f32,
    }

    impl gpui::Render for HairlineBox {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            use gpui::ParentElement;
            gpui::div()
                .relative()
                .w(px(self.width))
                .h(px(self.height))
                .child(gradient_hairline(
                    Hsla::white().opacity(0.9),
                    Hsla::black().opacity(0.1),
                    px(self.stroke),
                    px(self.radius),
                ))
        }
    }

    #[gpui::test]
    fn gradient_hairline_emits_a_single_path_instead_of_clip_strips(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        let handle = cx.add_window(|_, _| HairlineBox {
            width: 200.0,
            height: 34.0,
            stroke: 1.0,
            radius: 8.0,
        });
        let (paths, quads) = cx
            .update_window(handle.into(), |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
                let scene = window.rendered_scene();
                (scene.paths.len(), scene.quads.len())
            })
            .expect("window is open");
        assert_eq!(paths, 1);
        assert_eq!(quads, 0);

        handle
            .update(cx, |view, _, cx| {
                view.height = 0.0;
                cx.notify();
            })
            .expect("window is open");
        let (paths, quads) = cx
            .update_window(handle.into(), |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
                let scene = window.rendered_scene();
                (scene.paths.len(), scene.quads.len())
            })
            .expect("window is open");
        assert_eq!(paths, 0);
        assert_eq!(quads, 0);

        handle
            .update(cx, |view, _, cx| {
                view.height = 2.0;
                view.stroke = 2.0;
                cx.notify();
            })
            .expect("window is open");
        let (paths, quads) = cx
            .update_window(handle.into(), |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
                let scene = window.rendered_scene();
                (scene.paths.len(), scene.quads.len())
            })
            .expect("window is open");
        assert_eq!(paths, 0);
        assert!((1..=5).contains(&quads), "{quads}");
    }
}
