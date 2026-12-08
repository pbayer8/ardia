use ardia_theme::WindowTreatment;
use gpui::{
    BackdropAppearance, BackdropGradient, BackdropGradients, GrainLayer, VisualEffectLayers,
    VisualEffectMaterial,
};

use crate::primitives::theme_bridge::{backdrop_gradients, backdrop_spec_sized};
use crate::window::layout::Rect;

pub const DARK_BACKDROP_MATERIAL: i64 = 29;
pub const LIGHT_BACKDROP_MATERIAL: i64 = 13;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PeekBackdrop {
    pub material: VisualEffectMaterial,
    pub appearance: BackdropAppearance,
    pub layers: VisualEffectLayers,
}

pub(crate) fn surface(
    id: &'static str,
    backdrop: PeekBackdrop,
    state: gpui::VisualEffectState,
    under: gpui::Rgba,
    corners: gpui::Corners<gpui::Pixels>,
) -> impl gpui::IntoElement + gpui::ParentElement {
    use gpui::prelude::*;
    gpui::visual_effect(backdrop.material)
        .id(id)
        .debug_selector(move || id.into())
        .absolute()
        .inset_0()
        .rounded_tl(corners.top_left)
        .rounded_tr(corners.top_right)
        .rounded_bl(corners.bottom_left)
        .rounded_br(corners.bottom_right)
        .state(state)
        .emphasized(true)
        .appearance(backdrop.appearance)
        .layers(backdrop.layers)
        .bg(under)
}

pub fn peek_backdrop(
    treatment: &WindowTreatment,
    active: bool,
    window: [f32; 2],
    panel: Rect,
) -> PeekBackdrop {
    let focus = [panel.x + panel.w / 2.0, panel.y + panel.h / 2.0];
    let spec = backdrop_spec_sized(treatment, active, window, focus);
    let window_gradients = backdrop_gradients(treatment, window);
    let gradients = if window_gradients.is_empty() {
        let (start, end) = gradient_points(spec.gradient_angle, window);
        BackdropGradients {
            base: Some(BackdropGradient::new(
                [spec.top, spec.mid, spec.bottom]
                    .into_iter()
                    .zip(spec.gradient_stops),
                start,
                end,
            )),
            overlay: None,
            opacity: 1.0,
        }
    } else {
        window_gradients
    };
    let material = if treatment.dark {
        DARK_BACKDROP_MATERIAL
    } else {
        LIGHT_BACKDROP_MATERIAL
    };
    PeekBackdrop {
        material: VisualEffectMaterial::Raw(material),
        appearance: spec.appearance,
        layers: VisualEffectLayers {
            tint: Some(spec.base_tint),
            gradients: BackdropGradients {
                base: gradients
                    .base
                    .map(|gradient| reframe(&gradient, window, panel)),
                overlay: gradients
                    .overlay
                    .map(|gradient| reframe(&gradient, window, panel)),
                opacity: gradients.opacity,
            },
            grain: (spec.grain_intensity > 0.0).then_some(GrainLayer {
                texture: spec.grain_texture,
                intensity: spec.grain_intensity,
                seed: spec.grain_seed,
            }),
            display_p3: spec.display_p3,
        },
    }
}

fn gradient_points(angle: f32, [width, height]: [f32; 2]) -> ([f32; 2], [f32; 2]) {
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

pub fn reframe(
    gradient: &BackdropGradient,
    [width, height]: [f32; 2],
    panel: Rect,
) -> BackdropGradient {
    let (w, h) = (width.max(1.0), height.max(1.0));
    let [sx, sy] = gradient.start_point();
    let [ex, ey] = gradient.end_point();
    let along = [ex - sx, ey - sy];
    let length = along[0] * along[0] + along[1] * along[1];
    let stops = gradient
        .colors()
        .iter()
        .copied()
        .zip(gradient.locations().iter().copied());
    if !length.is_finite() || length <= f32::EPSILON || panel.w <= 0.0 || panel.h <= 0.0 {
        return BackdropGradient::new(stops, gradient.start_point(), gradient.end_point());
    }
    let k = [along[0] / length, along[1] / length];
    let origin = [panel.x / w, 1.0 - (panel.y + panel.h) / h];
    let slope = [k[0] * panel.w / w, k[1] * panel.h / h];
    let offset = k[0] * (origin[0] - sx) + k[1] * (origin[1] - sy);
    let reach = slope[0] * slope[0] + slope[1] * slope[1];
    if !reach.is_finite() || reach <= f32::EPSILON {
        return BackdropGradient::new(stops, gradient.start_point(), gradient.end_point());
    }
    let step = [slope[0] / reach, slope[1] / reach];
    let start = [-offset * step[0], -offset * step[1]];
    let end = [start[0] + step[0], start[1] + step[1]];
    BackdropGradient::new(stops, start, end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ardia_theme::{ProfileColor, Theme, ThemeFamily};
    use gpui::Rgba;

    fn t_at(gradient: &BackdropGradient, point: [f32; 2]) -> f32 {
        let [sx, sy] = gradient.start_point();
        let [ex, ey] = gradient.end_point();
        let along = [ex - sx, ey - sy];
        ((point[0] - sx) * along[0] + (point[1] - sy) * along[1])
            / (along[0] * along[0] + along[1] * along[1])
    }

    fn window_unit(window: [f32; 2], at: [f32; 2]) -> [f32; 2] {
        [at[0] / window[0], 1.0 - at[1] / window[1]]
    }

    fn panel_unit(panel: Rect, at: [f32; 2]) -> [f32; 2] {
        [
            (at[0] - panel.x) / panel.w,
            1.0 - (at[1] - panel.y) / panel.h,
        ]
    }

    #[test]
    fn a_reframed_gradient_shows_the_window_colour_at_every_panel_point() {
        let window = [1512.0, 949.0];
        let panel = Rect::new(4.0, 4.0, 233.0, 941.0);
        let colors = [
            Rgba {
                r: 1.0,
                g: 0.0,
                b: 0.0,
                a: 1.0,
            },
            Rgba {
                r: 0.0,
                g: 0.0,
                b: 1.0,
                a: 1.0,
            },
        ];
        for (start, end) in [
            ([0.5, 1.0], [0.5, 0.0]),
            ([0.0, 1.0], [1.0, 0.0]),
            ([0.1, 0.3], [0.8, 0.9]),
        ] {
            let window_gradient = BackdropGradient::even(&colors, start, end);
            let framed = reframe(&window_gradient, window, panel);
            for at in [[4.0, 4.0], [120.0, 500.0], [237.0, 945.0], [60.0, 30.0]] {
                let expected = t_at(&window_gradient, window_unit(window, at));
                let shown = t_at(&framed, panel_unit(panel, at));
                assert!((expected - shown).abs() < 1e-3, "{start:?} {at:?}");
            }
        }
    }

    #[test]
    fn the_peek_backdrop_uses_the_window_material_for_its_appearance() {
        let panel = Rect::new(4.0, 4.0, 233.0, 941.0);
        for (dark, material, appearance) in [
            (true, DARK_BACKDROP_MATERIAL, BackdropAppearance::Dark),
            (false, LIGHT_BACKDROP_MATERIAL, BackdropAppearance::Light),
        ] {
            let treatment =
                Theme::preset(ThemeFamily::Preset(ProfileColor::Plum), dark).treatment();
            let backdrop = peek_backdrop(&treatment, true, [1512.0, 949.0], panel);
            assert_eq!(backdrop.material, VisualEffectMaterial::Raw(material));
            assert_eq!(backdrop.appearance, appearance);
            assert!(backdrop.layers.tint.is_some());
            assert!(!backdrop.layers.gradients.is_empty());
        }
    }
}
