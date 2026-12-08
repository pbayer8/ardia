use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    BackdropGradient, BackdropGradients, BackdropLayerSpec, IntoElement, Pixels, Point,
    RenderImage, Rgba, Window,
};

use crate::primitives::theme_bridge::blend_backdrops;
use crate::window::backdrop_fallback::{FallbackBackdrop, GrainKey, GrainPaint, PanelFallback};
use crate::window::motion::Curve;

pub const CROSS_FADE: Duration = Duration::from_millis(ardia_theme::motion::PROFILE_SETTLE_MS);

#[derive(Default)]
pub struct BackdropDriver {
    shown: Option<BackdropLayerSpec>,
    target: Option<BackdropLayerSpec>,
    fade: Option<(BackdropLayerSpec, Instant)>,
    lights: Option<Point<Pixels>>,
    size: Option<[f32; 4]>,
    gradients: BackdropGradients,
    gradients_shown: Option<BackdropGradients>,
    gradient_fade: Option<(BackdropGradients, Instant)>,
    gradient_override: Option<BackdropGradients>,
    raster: Option<(FallbackRaster, Arc<RenderImage>)>,
    grain: Option<(GrainKey, Arc<RenderImage>)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct FallbackRaster {
    backdrop: FallbackBackdrop,
    size: [u32; 2],
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp_rgba(a: Rgba, b: Rgba, t: f32) -> Rgba {
    Rgba {
        r: lerp(a.r, b.r, t),
        g: lerp(a.g, b.g, t),
        b: lerp(a.b, b.b, t),
        a: lerp(a.a, b.a, t),
    }
}

fn faded(gradient: &BackdropGradient, alpha: f32) -> BackdropGradient {
    BackdropGradient::new(
        gradient
            .colors()
            .iter()
            .zip(gradient.locations())
            .map(|(color, location)| {
                (
                    Rgba {
                        a: color.a * alpha,
                        ..*color
                    },
                    *location,
                )
            }),
        gradient.start_point(),
        gradient.end_point(),
    )
}

pub(crate) fn sample_gradient(gradient: &BackdropGradient, position: f32) -> Rgba {
    let stops = gradient.locations();
    let colors = gradient.colors();
    let upper = stops.partition_point(|&stop| stop < position);
    match upper {
        0 => colors.first().copied().unwrap_or_default(),
        i if i == stops.len() => colors[i - 1],
        i => {
            let start = stops[i - 1];
            let fraction = (position - start) / (stops[i] - start);
            lerp_rgba(colors[i - 1], colors[i], fraction)
        }
    }
}

fn is_uniform(gradient: &BackdropGradient) -> bool {
    gradient
        .colors()
        .windows(2)
        .all(|colors| colors[0] == colors[1])
}

pub fn blend_gradient(
    from: Option<&BackdropGradient>,
    to: Option<&BackdropGradient>,
    t: f32,
) -> Option<BackdropGradient> {
    match (from, to) {
        (None, None) => None,
        (Some(from), None) => Some(faded(from, 1.0 - t)),
        (None, Some(to)) => Some(faded(to, t)),
        (Some(from), Some(to)) => {
            let different_stop_counts = from.len() != to.len();
            let (start, end) = if different_stop_counts && is_uniform(from) {
                (to.start_point(), to.end_point())
            } else if different_stop_counts && is_uniform(to) {
                (from.start_point(), from.end_point())
            } else {
                (
                    std::array::from_fn(|i| lerp(from.start_point()[i], to.start_point()[i], t)),
                    std::array::from_fn(|i| lerp(from.end_point()[i], to.end_point()[i], t)),
                )
            };
            if from.len() == to.len() {
                Some(BackdropGradient::new(
                    from.colors()
                        .iter()
                        .zip(to.colors())
                        .zip(from.locations().iter().zip(to.locations()))
                        .map(|((a, b), (la, lb))| (lerp_rgba(*a, *b, t), lerp(*la, *lb, t))),
                    start,
                    end,
                ))
            } else {
                let stops = if from.len() > to.len() { from } else { to }.locations();
                Some(BackdropGradient::new(
                    stops.iter().copied().map(|position| {
                        (
                            lerp_rgba(
                                sample_gradient(from, position),
                                sample_gradient(to, position),
                                t,
                            ),
                            position,
                        )
                    }),
                    start,
                    end,
                ))
            }
        }
    }
}

pub fn blend_gradients(
    from: &BackdropGradients,
    to: &BackdropGradients,
    t: f32,
) -> BackdropGradients {
    let t = t.clamp(0.0, 1.0);
    BackdropGradients {
        base: blend_gradient(from.base.as_ref(), to.base.as_ref(), t),
        overlay: blend_gradient(from.overlay.as_ref(), to.overlay.as_ref(), t),
        opacity: match (from.base.is_some(), to.base.is_some()) {
            (true, true) | (false, false) => lerp(from.opacity, to.opacity, t),
            (true, false) => from.opacity,
            (false, true) => to.opacity,
        },
    }
}

impl BackdropDriver {
    pub fn target(&self) -> Option<&BackdropLayerSpec> {
        self.target.as_ref()
    }

    pub fn shown(&self) -> Option<&BackdropLayerSpec> {
        self.shown.as_ref()
    }

    pub fn aim(&mut self, spec: BackdropLayerSpec, cross_fade: bool, now: Instant) {
        if self.target == Some(spec) {
            return;
        }
        self.fade = match (cross_fade, self.shown) {
            (true, Some(shown)) => Some((shown, now)),
            _ => None,
        };
        self.target = Some(spec);
    }

    pub fn aim_gradients(&mut self, gradients: BackdropGradients) {
        if gradients != self.gradients
            && let Some((_, start)) = self.fade
        {
            let from = self.gradients_shown.unwrap_or(self.gradients);
            self.gradient_fade = Some((from, start));
        }
        self.gradients = gradients;
    }

    pub fn override_gradients(&mut self, gradients: Option<BackdropGradients>) {
        if gradients.is_none() && self.gradient_override.is_some() {
            self.gradient_fade = None;
        }
        self.gradient_override = gradients;
    }

    pub fn gradients_overridden(&self) -> bool {
        self.gradient_override.is_some()
    }

    pub fn gradients(&self) -> BackdropGradients {
        self.gradients
    }

    pub fn fit(&mut self, look: &crate::look::Look, window: &Window) {
        let viewport = window.viewport_size();
        let size = [f32::from(viewport.width), f32::from(viewport.height)];
        let frame = [size[0], size[1], size[0] / 2.0, size[1] / 2.0];
        if self.size != Some(frame) {
            let spec = look.backdrop_in(
                crate::window::looks_active(window),
                size,
                [frame[2], frame[3]],
            );
            self.resize(frame, spec);
        }
        self.aim_gradients(look.backdrop_gradients(size));
    }

    pub fn size(&self) -> Option<[f32; 4]> {
        self.size
    }

    pub fn resize(&mut self, size: [f32; 4], spec: BackdropLayerSpec) {
        self.size = Some(size);
        self.target = Some(spec);
    }

    pub fn apply(&mut self, window: &mut Window, now: Instant) -> bool {
        let Some(target) = self.target else {
            return false;
        };
        let (spec, running) = match self.fade {
            Some((from, start)) => {
                let t =
                    now.saturating_duration_since(start).as_secs_f32() / CROSS_FADE.as_secs_f32();
                if t >= 1.0 {
                    self.fade = None;
                    (target, false)
                } else {
                    (
                        blend_backdrops(&from, &target, Curve::EaseOut.apply(t)),
                        true,
                    )
                }
            }
            None => (target, false),
        };
        let layer_changed = self.shown != Some(spec);
        if layer_changed {
            window.set_backdrop_layer(Some(spec));
            self.shown = Some(spec);
        }
        let (gradients, gradients_running) = match (self.gradient_override, self.gradient_fade) {
            (Some(gradients), _) => (gradients, false),
            (None, Some((from, start))) => {
                let t =
                    now.saturating_duration_since(start).as_secs_f32() / CROSS_FADE.as_secs_f32();
                if t >= 1.0 {
                    self.gradient_fade = None;
                    (self.gradients, false)
                } else {
                    (
                        blend_gradients(&from, &self.gradients, Curve::EaseOut.apply(t)),
                        true,
                    )
                }
            }
            (None, None) => (self.gradients, false),
        };
        if layer_changed || self.gradients_shown != Some(gradients) {
            window.set_backdrop_gradients(gradients);
            self.gradients_shown = Some(gradients);
        }
        running || gradients_running
    }

    pub fn place_lights(&mut self, origin: Point<Pixels>, window: &mut Window) {
        if self.lights != Some(origin) {
            window.set_traffic_light_origin(origin);
            self.lights = Some(origin);
        }
    }

    pub fn lights(&self) -> Option<Point<Pixels>> {
        self.lights
    }

    pub fn fallback_backdrop(&self, window: &Window) -> Option<FallbackBackdrop> {
        if window.composites_visual_effects() {
            return None;
        }
        Some(FallbackBackdrop {
            spec: self.shown.or(self.target)?,
            gradients: self.gradients_shown.unwrap_or(self.gradients),
            active: crate::window::looks_active(window),
        })
    }

    pub fn fallback_image(&self) -> Option<&Arc<RenderImage>> {
        self.raster.as_ref().map(|(_, image)| image)
    }

    pub fn fallback_grain(&self) -> Option<(GrainKey, &Arc<RenderImage>)> {
        self.grain.as_ref().map(|(key, image)| (*key, image))
    }

    pub fn panel_fallback(&self, window: &Window) -> Option<PanelFallback> {
        let backdrop = self.fallback_backdrop(window)?;
        let image = Arc::clone(self.fallback_image()?);
        let wanted = backdrop.grain_key(window.scale_factor());
        let grain = self
            .grain
            .as_ref()
            .filter(|(key, _)| Some(*key) == wanted)
            .map(|(key, image)| GrainPaint {
                image: Arc::clone(image),
                points: key.texture.points(),
                opacity: backdrop.grain_opacity(),
            });
        Some(PanelFallback { image, grain })
    }

    pub fn fallback(&mut self, window: &mut Window) -> Option<impl IntoElement + use<>> {
        let Some(backdrop) = self.fallback_backdrop(window) else {
            self.retire_raster(None, window);
            self.retire_grain(None, window);
            return None;
        };
        let viewport = window.viewport_size();
        let size = [f32::from(viewport.width), f32::from(viewport.height)]
            .map(|side| side.round().max(1.0));
        let key = FallbackRaster {
            backdrop,
            size: size.map(|side| side as u32),
        };
        let image = match &self.raster {
            Some((shown, image)) if *shown == key => Arc::clone(image),
            _ => {
                let image = backdrop.image(size);
                self.retire_raster(Some((key, Arc::clone(&image))), window);
                image
            }
        };
        let grain = self.grain_paint(&backdrop, window);
        Some(crate::window::backdrop_fallback::element(image, grain))
    }

    fn grain_paint(
        &mut self,
        backdrop: &FallbackBackdrop,
        window: &mut Window,
    ) -> Option<GrainPaint> {
        let Some(key) = backdrop.grain_key(window.scale_factor()) else {
            self.retire_grain(None, window);
            return None;
        };
        let image = match &self.grain {
            Some((shown, image)) if *shown == key => Arc::clone(image),
            _ => {
                let image = crate::window::backdrop_fallback::grain_image(key);
                self.retire_grain(Some((key, Arc::clone(&image))), window);
                image
            }
        };
        Some(GrainPaint {
            image,
            points: key.texture.points(),
            opacity: backdrop.grain_opacity(),
        })
    }

    fn retire_raster(
        &mut self,
        next: Option<(FallbackRaster, Arc<RenderImage>)>,
        window: &mut Window,
    ) {
        let Some((_, stale)) = std::mem::replace(&mut self.raster, next) else {
            return;
        };
        drop_next_frame(stale, window);
    }

    fn retire_grain(&mut self, next: Option<(GrainKey, Arc<RenderImage>)>, window: &mut Window) {
        let Some((_, stale)) = std::mem::replace(&mut self.grain, next) else {
            return;
        };
        drop_next_frame(stale, window);
    }
}

fn drop_next_frame(stale: Arc<RenderImage>, window: &mut Window) {
    window.on_next_frame(move |window, _| {
        if let Err(error) = window.drop_image(stale) {
            log::warn!("the old window backdrop could not be freed: {error:#}");
        }
    });
}

#[cfg(test)]
mod gradient_tests {
    use super::*;

    fn stop(color: f32) -> BackdropGradient {
        BackdropGradient::even(
            &[
                Rgba {
                    r: color,
                    g: color,
                    b: color,
                    a: 1.0,
                },
                Rgba {
                    r: color,
                    g: 0.0,
                    b: 0.0,
                    a: 1.0,
                },
            ],
            [0.0, 0.0],
            [10.0, 10.0],
        )
    }

    #[test]
    fn gradients_blend_stop_by_stop() {
        let mixed = blend_gradient(Some(&stop(0.0)), Some(&stop(1.0)), 0.25).expect("both");
        assert!((mixed.colors()[0].r - 0.25).abs() < 1e-5);
        assert_eq!(mixed.len(), 2);
    }

    #[test]
    fn different_stop_counts_keep_their_color_at_the_midpoint() {
        let solid = stop(0.4).colors()[0];
        let from = BackdropGradient::even(&[solid, solid], [10.0, 10.0], [0.0, 0.0]);
        let to = BackdropGradient::even(
            &[
                stop(0.2).colors()[0],
                stop(0.6).colors()[0],
                stop(0.8).colors()[0],
            ],
            [0.0, 0.0],
            [10.0, 10.0],
        );
        let mixed = blend_gradient(Some(&from), Some(&to), 0.5).expect("both");
        assert_eq!(mixed.len(), to.len());
        assert_eq!(mixed.start_point(), to.start_point());
        assert_eq!(mixed.end_point(), to.end_point());
        assert!(mixed.colors().iter().all(|color| color.a == 1.0));
        assert!((mixed.colors()[1].r - 0.5).abs() < 1e-5);
    }

    #[test]
    fn a_gradient_fades_out_toward_a_plain_backdrop() {
        let out = blend_gradient(Some(&stop(1.0)), None, 0.75).expect("from");
        assert!((out.colors()[0].a - 0.25).abs() < 1e-5);
        let incoming = blend_gradient(None, Some(&stop(1.0)), 0.4).expect("to");
        assert!((incoming.colors()[0].a - 0.4).abs() < 1e-5);
        assert!(blend_gradient(None, None, 0.5).is_none());
    }
}
