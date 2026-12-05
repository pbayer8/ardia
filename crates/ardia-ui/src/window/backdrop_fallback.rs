use std::sync::Arc;

use gpui::{
    BackdropAppearance, BackdropGradient, BackdropGradients, BackdropLayerSpec, Bounds, Corners,
    IntoElement, Pixels, RenderImage, Rgba, Styled, canvas, point, px, size,
};
use image::RgbaImage;

use crate::window::backdrop::sample_gradient;

pub const RASTER_LONG_SIDE: f32 = 128.0;
pub const RASTER_BORDER: u32 = 1;
const DEGENERATE_GRADIENT_LENGTH: f32 = 1e-9;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FallbackBackdrop {
    pub spec: BackdropLayerSpec,
    pub gradients: BackdropGradients,
    pub active: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Premultiplied {
    r: f32,
    g: f32,
    b: f32,
    a: f32,
}

impl Premultiplied {
    fn of(color: Rgba) -> Self {
        let a = color.a.clamp(0.0, 1.0);
        Self {
            r: color.r.clamp(0.0, 1.0) * a,
            g: color.g.clamp(0.0, 1.0) * a,
            b: color.b.clamp(0.0, 1.0) * a,
            a,
        }
    }

    fn over(self, under: Self) -> Self {
        let rest = 1.0 - self.a;
        Self {
            r: self.r + under.r * rest,
            g: self.g + under.g * rest,
            b: self.b + under.b * rest,
            a: self.a + under.a * rest,
        }
    }

    fn scaled(self, opacity: f32) -> Self {
        let opacity = opacity.clamp(0.0, 1.0);
        Self {
            r: self.r * opacity,
            g: self.g * opacity,
            b: self.b * opacity,
            a: self.a * opacity,
        }
    }

    fn opaque(self) -> Rgba {
        Rgba {
            r: self.r.clamp(0.0, 1.0),
            g: self.g.clamp(0.0, 1.0),
            b: self.b.clamp(0.0, 1.0),
            a: 1.0,
        }
    }
}

impl FallbackBackdrop {
    pub fn dark(&self) -> bool {
        self.spec.appearance != BackdropAppearance::Light
    }

    pub fn material(&self) -> Rgba {
        let grey = ardia_theme::profile_theme::backdrop_under_grey(0.0, self.dark()) as f32;
        Rgba {
            r: grey,
            g: grey,
            b: grey,
            a: 1.0,
        }
    }

    pub fn overlay_opacity(&self) -> f32 {
        if self.active {
            self.spec.active_opacity
        } else {
            self.spec.inactive_opacity
        }
    }

    pub fn base_gradient(&self, size: [f32; 2]) -> BackdropGradient {
        self.gradients.base.unwrap_or_else(|| {
            let (start, end) = spec_gradient_points(self.spec.gradient_angle, size[0], size[1]);
            BackdropGradient::new(
                [self.spec.top, self.spec.mid, self.spec.bottom]
                    .into_iter()
                    .zip(self.spec.gradient_stops),
                start,
                end,
            )
        })
    }

    pub fn color_at(&self, at: [f32; 2], size: [f32; 2]) -> Rgba {
        self.shade(&self.base_gradient(size), at, size)
    }

    fn shade(&self, base: &BackdropGradient, at: [f32; 2], size: [f32; 2]) -> Rgba {
        let base = Premultiplied::of(gradient_color(base, at, size));
        let group = match &self.gradients.overlay {
            Some(overlay) => Premultiplied::of(gradient_color(overlay, at, size)).over(base),
            None => base,
        }
        .scaled(self.gradients.opacity);
        let stack = group.over(Premultiplied::of(self.spec.base_tint));
        stack
            .scaled(self.overlay_opacity())
            .over(Premultiplied::of(self.material()))
            .opaque()
    }

    pub fn raster_size(size: [f32; 2]) -> [u32; 2] {
        let [width, height] = size.map(|side| if side.is_finite() { side.max(1.0) } else { 1.0 });
        let scale = RASTER_LONG_SIDE / width.max(height);
        [width, height].map(|side| (side * scale).round().clamp(1.0, RASTER_LONG_SIDE) as u32)
    }

    pub fn raster(&self, size: [f32; 2]) -> RgbaImage {
        let [columns, rows] = Self::raster_size(size);
        let base = self.base_gradient(size);
        let inside = |index: u32, count: u32| index.saturating_sub(RASTER_BORDER).min(count - 1);
        RgbaImage::from_fn(
            columns + 2 * RASTER_BORDER,
            rows + 2 * RASTER_BORDER,
            |column, row| {
                let at = [
                    (inside(column, columns) as f32 + 0.5) / columns as f32 * size[0],
                    (inside(row, rows) as f32 + 0.5) / rows as f32 * size[1],
                ];
                let color = self.shade(&base, at, size);
                let byte = |value: f32| (value * 255.0).round() as u8;
                image::Rgba([byte(color.r), byte(color.g), byte(color.b), 255])
            },
        )
    }

    pub fn image(&self, size: [f32; 2]) -> Arc<RenderImage> {
        Arc::new(RenderImage::new([image::Frame::new(
            crate::content::drag_card::bgra_from_rgba(self.raster(size)),
        )]))
    }
}

pub fn image_bounds(frame: Bounds<Pixels>, interior: [u32; 2]) -> Bounds<Pixels> {
    let border = RASTER_BORDER as f32;
    let texel = [
        f32::from(frame.size.width) / interior[0].max(1) as f32,
        f32::from(frame.size.height) / interior[1].max(1) as f32,
    ];
    Bounds::new(
        point(
            frame.origin.x - px(texel[0] * border),
            frame.origin.y - px(texel[1] * border),
        ),
        size(
            frame.size.width + px(2.0 * texel[0] * border),
            frame.size.height + px(2.0 * texel[1] * border),
        ),
    )
}

pub fn element(image: Arc<RenderImage>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |frame, (), window, _| {
            let raster = image.size(0);
            let interior = [raster.width.0, raster.height.0]
                .map(|side| (side.max(0) as u32).saturating_sub(2 * RASTER_BORDER));
            let painted = image_bounds(frame, interior);
            if let Err(error) =
                window.paint_image(frame, painted, Corners::default(), image, 0, false)
            {
                log::warn!("the window backdrop could not paint: {error:#}");
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

pub fn spec_gradient_points(angle: f32, width: f32, height: f32) -> ([f32; 2], [f32; 2]) {
    let radians = angle.to_radians();
    let (dx, dy) = (radians.sin(), radians.cos());
    let (reach_x, reach_y) = if width > 0.0 && height > 0.0 {
        let half = (width * dx.abs() + height * dy.abs()) / 2.0;
        (dx * half / width, dy * half / height)
    } else {
        (dx / 2.0, dy / 2.0)
    };
    (
        [0.5 - reach_x, 0.5 - reach_y],
        [0.5 + reach_x, 0.5 + reach_y],
    )
}

pub fn gradient_position(gradient: &BackdropGradient, at: [f32; 2], size: [f32; 2]) -> f32 {
    let flipped = |unit: [f32; 2]| [unit[0], 1.0 - unit[1]];
    let start = flipped(gradient.start_point());
    let end = flipped(gradient.end_point());
    let axis = [end[0] - start[0], end[1] - start[1]];
    let length = axis[0] * axis[0] + axis[1] * axis[1];
    if !length.is_finite() || length < DEGENERATE_GRADIENT_LENGTH {
        return 1.0;
    }
    let unit = [0, 1].map(|axis| {
        if size[axis] > 0.0 && size[axis].is_finite() {
            at[axis] / size[axis]
        } else {
            0.5
        }
    });
    ((unit[0] - start[0]) * axis[0] + (unit[1] - start[1]) * axis[1]) / length
}

pub fn gradient_color(gradient: &BackdropGradient, at: [f32; 2], size: [f32; 2]) -> Rgba {
    if gradient.is_empty() {
        return Rgba::default();
    }
    sample_gradient(gradient, gradient_position(gradient, at, size))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: [f32; 2] = [1200.0, 760.0];

    fn color(r: f32, g: f32, b: f32, a: f32) -> Rgba {
        Rgba { r, g, b, a }
    }

    fn close(a: Rgba, b: Rgba) -> bool {
        [(a.r, b.r), (a.g, b.g), (a.b, b.b), (a.a, b.a)]
            .iter()
            .all(|(x, y)| (x - y).abs() < 2e-3)
    }

    fn clear_spec(appearance: BackdropAppearance) -> BackdropLayerSpec {
        BackdropLayerSpec {
            top: Rgba::default(),
            mid: Rgba::default(),
            bottom: Rgba::default(),
            base_tint: Rgba::default(),
            ..BackdropLayerSpec::treatment(appearance, color(0.5, 0.5, 0.5, 1.0))
        }
    }

    fn over_material(backdrop: &FallbackBackdrop, top: Rgba, alpha: f32) -> Rgba {
        let material = backdrop.material();
        color(
            top.r * alpha + material.r * (1.0 - alpha),
            top.g * alpha + material.g * (1.0 - alpha),
            top.b * alpha + material.b * (1.0 - alpha),
            1.0,
        )
    }

    #[test]
    fn the_material_is_an_opaque_grey_that_follows_the_appearance() {
        let dark = FallbackBackdrop {
            spec: clear_spec(BackdropAppearance::Dark),
            gradients: BackdropGradients::default(),
            active: true,
        };
        let light = FallbackBackdrop {
            spec: clear_spec(BackdropAppearance::Light),
            ..dark
        };
        assert!(dark.material().r < 0.3, "{:?}", dark.material());
        assert!(light.material().r > 0.8, "{:?}", light.material());
        assert!(close(dark.color_at([600.0, 380.0], SIZE), dark.material()));
        assert!(close(light.color_at([10.0, 10.0], SIZE), light.material()));
    }

    #[test]
    fn the_base_tint_sits_on_the_material() {
        let tint = color(0.0, 0.0, 0.0, 0.4);
        let backdrop = FallbackBackdrop {
            spec: BackdropLayerSpec {
                base_tint: tint,
                ..clear_spec(BackdropAppearance::Light)
            },
            gradients: BackdropGradients::default(),
            active: true,
        };
        assert!(close(
            backdrop.color_at([300.0, 300.0], SIZE),
            over_material(&backdrop, tint, 0.4)
        ));
    }

    #[test]
    fn gradients_land_their_end_colours_where_core_animation_does() {
        let top = color(1.0, 0.0, 0.0, 1.0);
        let bottom = color(0.0, 0.0, 1.0, 1.0);
        for angle in [0.0_f32, 45.0, 90.0, 135.0, 180.0, 225.0, 300.0] {
            let (start, end) = spec_gradient_points(angle, SIZE[0], SIZE[1]);
            let gradient = BackdropGradient::even(&[top, bottom], start, end);
            let at = |unit: [f32; 2]| [unit[0] * SIZE[0], (1.0 - unit[1]) * SIZE[1]];
            let (from, to) = (at(start), at(end));
            assert!(
                close(gradient_color(&gradient, from, SIZE), top),
                "angle {angle}: the start point shows the first colour"
            );
            assert!(
                close(gradient_color(&gradient, to, SIZE), bottom),
                "angle {angle}: the end point shows the last colour"
            );
            let middle = [(from[0] + to[0]) / 2.0, (from[1] + to[1]) / 2.0];
            assert!(
                close(
                    gradient_color(&gradient, middle, SIZE),
                    color(0.5, 0.0, 0.5, 1.0)
                ),
                "angle {angle}: halfway is an even mix"
            );
        }
    }

    #[test]
    fn a_top_to_bottom_spec_gradient_runs_down_the_window() {
        let backdrop = FallbackBackdrop {
            spec: BackdropLayerSpec {
                top: color(1.0, 1.0, 1.0, 1.0),
                mid: color(0.5, 0.5, 0.5, 1.0),
                bottom: color(0.0, 0.0, 0.0, 1.0),
                gradient_angle: 180.0,
                ..clear_spec(BackdropAppearance::Dark)
            },
            gradients: BackdropGradients::default(),
            active: true,
        };
        assert!(close(
            backdrop.color_at([600.0, 0.0], SIZE),
            color(1.0, 1.0, 1.0, 1.0)
        ));
        assert!(close(
            backdrop.color_at([600.0, 760.0], SIZE),
            color(0.0, 0.0, 0.0, 1.0)
        ));
    }

    #[test]
    fn interior_stops_survive_where_the_ends_match() {
        let black = color(0.0, 0.0, 0.0, 1.0);
        let white = color(1.0, 1.0, 1.0, 1.0);
        let gradients = BackdropGradients {
            base: Some(BackdropGradient::even(
                &[black, white, black],
                [0.5, 1.0],
                [0.5, 0.0],
            )),
            overlay: None,
            opacity: 1.0,
        };
        let backdrop = FallbackBackdrop {
            spec: clear_spec(BackdropAppearance::Dark),
            gradients,
            active: true,
        };
        assert!(close(backdrop.color_at([600.0, 0.0], SIZE), black));
        assert!(close(backdrop.color_at([600.0, 760.0], SIZE), black));
        assert!(
            close(backdrop.color_at([600.0, 380.0], SIZE), white),
            "the white interior stop shows halfway down: {:?}",
            backdrop.color_at([600.0, 380.0], SIZE)
        );
    }

    #[test]
    fn a_profile_swipe_keeps_the_interior_of_its_cross_faded_gradient() {
        let black = color(0.0, 0.0, 0.0, 1.0);
        let white = color(1.0, 1.0, 1.0, 1.0);
        let from = BackdropGradients {
            base: Some(BackdropGradient::even(
                &[black, black],
                [0.5, 1.0],
                [0.5, 0.0],
            )),
            overlay: None,
            opacity: 1.0,
        };
        let to = BackdropGradients {
            base: Some(BackdropGradient::even(
                &[black, white, black],
                [0.5, 1.0],
                [0.5, 0.0],
            )),
            overlay: None,
            opacity: 1.0,
        };
        let halfway = crate::window::backdrop::blend_gradients(&from, &to, 0.5);
        let backdrop = FallbackBackdrop {
            spec: clear_spec(BackdropAppearance::Dark),
            gradients: halfway,
            active: true,
        };
        let middle = backdrop.color_at([600.0, 380.0], SIZE);
        assert!(close(backdrop.color_at([600.0, 0.0], SIZE), black));
        assert!(
            close(middle, color(0.5, 0.5, 0.5, 1.0)),
            "halfway through the swipe the interior is half lit: {middle:?}"
        );
    }

    #[test]
    fn a_translucent_theme_fades_its_gradients_as_one_group() {
        let red = color(1.0, 0.0, 0.0, 1.0);
        let blue = color(0.0, 0.0, 1.0, 1.0);
        let gradients = BackdropGradients {
            base: Some(BackdropGradient::even(&[red, red], [0.0, 1.0], [1.0, 0.0])),
            overlay: Some(BackdropGradient::even(
                &[blue, blue],
                [0.0, 1.0],
                [1.0, 0.0],
            )),
            opacity: 0.5,
        };
        let backdrop = FallbackBackdrop {
            spec: clear_spec(BackdropAppearance::Dark),
            gradients,
            active: true,
        };
        let shown = backdrop.color_at([600.0, 380.0], SIZE);
        assert!(
            close(shown, over_material(&backdrop, blue, 0.5)),
            "the opaque overlay hides the base before the group fades, so no red shows: {shown:?}"
        );
    }

    #[test]
    fn theme_gradients_follow_their_oklab_stops() {
        let colors = [
            color(0.2, 0.7, 0.4, 1.0),
            color(0.9, 0.3, 0.6, 1.0),
            color(0.1, 0.1, 0.9, 1.0),
        ];
        let gradients = BackdropGradients::arc(135.0, &colors, SIZE);
        let base = gradients.base.expect("a base");
        assert!(base.len() > 3);
        let backdrop = FallbackBackdrop {
            spec: clear_spec(BackdropAppearance::Dark),
            gradients: BackdropGradients {
                overlay: None,
                ..gradients
            },
            active: true,
        };
        for at in [[100.0, 100.0], [600.0, 380.0], [1100.0, 700.0]] {
            let expected = sample_gradient(&base, gradient_position(&base, at, SIZE));
            assert!(close(
                backdrop.color_at(at, SIZE),
                Rgba { a: 1.0, ..expected }
            ));
        }
    }

    #[test]
    fn an_inactive_window_uses_the_inactive_opacity() {
        let tint = color(0.0, 0.0, 0.0, 0.6);
        let spec = BackdropLayerSpec {
            base_tint: tint,
            active_opacity: 1.0,
            inactive_opacity: 0.5,
            ..clear_spec(BackdropAppearance::Light)
        };
        let active = FallbackBackdrop {
            spec,
            gradients: BackdropGradients::default(),
            active: true,
        };
        let inactive = FallbackBackdrop {
            active: false,
            ..active
        };
        assert!(close(
            active.color_at([10.0, 10.0], SIZE),
            over_material(&active, tint, 0.6)
        ));
        assert!(close(
            inactive.color_at([10.0, 10.0], SIZE),
            over_material(&inactive, tint, 0.3)
        ));
    }

    #[test]
    fn the_raster_keeps_the_window_aspect_and_is_opaque() {
        assert_eq!(FallbackBackdrop::raster_size(SIZE), [128, 81]);
        assert_eq!(FallbackBackdrop::raster_size([400.0, 900.0]), [57, 128]);
        assert_eq!(FallbackBackdrop::raster_size([0.0, 0.0]), [128, 128]);
        let backdrop = FallbackBackdrop {
            spec: BackdropLayerSpec {
                top: color(1.0, 1.0, 1.0, 1.0),
                mid: color(0.5, 0.5, 0.5, 1.0),
                bottom: color(0.0, 0.0, 0.0, 1.0),
                gradient_angle: 180.0,
                ..clear_spec(BackdropAppearance::Dark)
            },
            gradients: BackdropGradients::default(),
            active: true,
        };
        let raster = backdrop.raster(SIZE);
        assert_eq!(raster.dimensions(), (130, 83));
        assert!(raster.pixels().all(|pixel| pixel.0[3] == 255));
        assert!(raster.get_pixel(65, 1).0[0] > 240);
        assert!(raster.get_pixel(65, 81).0[0] < 15);
    }

    #[test]
    fn the_raster_repeats_its_edge_texels_in_a_one_texel_border() {
        let red = color(1.0, 0.0, 0.0, 1.0);
        let blue = color(0.0, 0.0, 1.0, 1.0);
        let backdrop = FallbackBackdrop {
            spec: clear_spec(BackdropAppearance::Dark),
            gradients: BackdropGradients {
                base: Some(BackdropGradient::even(&[red, blue], [0.0, 0.0], [1.0, 1.0])),
                overlay: None,
                opacity: 1.0,
            },
            active: true,
        };
        let raster = backdrop.raster(SIZE);
        let (width, height) = raster.dimensions();
        for column in 0..width {
            assert_eq!(raster.get_pixel(column, 0), raster.get_pixel(column, 1));
            assert_eq!(
                raster.get_pixel(column, height - 1),
                raster.get_pixel(column, height - 2)
            );
        }
        for row in 0..height {
            assert_eq!(raster.get_pixel(0, row), raster.get_pixel(1, row));
            assert_eq!(
                raster.get_pixel(width - 1, row),
                raster.get_pixel(width - 2, row)
            );
        }
        assert_ne!(raster.get_pixel(1, 1), raster.get_pixel(width - 2, 1));
    }

    #[test]
    fn the_image_reaches_one_texel_past_the_window_on_every_side() {
        let frame = Bounds::new(point(px(0.0), px(0.0)), size(px(1920.0), px(1080.0)));
        let interior = [128, 72];
        let painted = image_bounds(frame, interior);
        let texel = [1920.0 / 128.0, 1080.0 / 72.0];
        assert!((f32::from(painted.origin.x) + texel[0]).abs() < 1e-3);
        assert!((f32::from(painted.origin.y) + texel[1]).abs() < 1e-3);
        assert!((f32::from(painted.size.width) - (1920.0 + 2.0 * texel[0])).abs() < 1e-3);
        assert!((f32::from(painted.size.height) - (1080.0 + 2.0 * texel[1])).abs() < 1e-3);
        let texels = (interior[0] + 2 * RASTER_BORDER) as f32;
        let edge_uv = (f32::from(frame.origin.x) - f32::from(painted.origin.x))
            / f32::from(painted.size.width);
        assert!(
            (edge_uv - 1.0 / texels).abs() < 1e-5,
            "the window edge samples between the border texel and the first real one: {edge_uv}"
        );
        assert!(edge_uv > 0.5 / texels);
        assert_eq!(painted.intersect(&frame), frame);
    }

    #[test]
    fn angled_gradients_project_in_unit_space_like_core_animation() {
        let size = [800.0, 200.0];
        let (start, end) = gpui::arc_base_points(135.0, size);
        let gradient = BackdropGradient::even(
            &[color(0.0, 0.0, 0.0, 1.0), color(1.0, 1.0, 1.0, 1.0)],
            start,
            end,
        );
        let s = [start[0], 1.0 - start[1]];
        let g = [end[0] - start[0], start[1] - end[1]];
        let g2 = g[0] * g[0] + g[1] * g[1];
        for at in [[450.0, 120.0], [0.0, 0.0], [800.0, 200.0], [200.0, 160.0]] {
            let model = ((at[0] / size[0] - s[0]) * g[0] + (at[1] / size[1] - s[1]) * g[1]) / g2;
            let shown = gradient_position(&gradient, at, size);
            assert!(
                (shown - model).abs() < 1e-4,
                "{at:?}: {shown} against the theme model's {model}"
            );
        }
        assert!((gradient_position(&gradient, [450.0, 120.0], size) - 0.7765).abs() < 1e-3);
    }
}
