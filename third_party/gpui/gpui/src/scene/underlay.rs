use super::group::GroupNative;
use super::{
    DrawOrder, LiquidGlassRegion, PaintOperation, Primitive, Quad, Scene, Shadow,
    VisualEffectRegion,
};
use crate::{BackgroundTag, Bounds, Corners, Point, Rgba, ScaledPixels, point};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Layer {
    Paint { covers: bool },
    Native { alpha: f32, covers: bool },
}

impl Scene {
    #[allow(missing_docs)]
    pub fn native_underlay(
        &self,
        below: Option<DrawOrder>,
        visible: Bounds<ScaledPixels>,
    ) -> Option<f32> {
        if visible.is_empty() || self.natives_beneath(below, visible).is_empty() {
            return Some(0.);
        }
        fold_underlay(
            Some(0.),
            self.underlay_steps(below, visible)
                .into_iter()
                .map(|(_, layer)| layer),
        )
    }

    #[allow(missing_docs)]
    pub fn native_underlay_over(
        &self,
        window_base: f32,
        below: Option<DrawOrder>,
        visible: Bounds<ScaledPixels>,
    ) -> Option<f32> {
        if visible.is_empty() {
            return Some(0.);
        }
        let window_base = if window_base.is_finite() {
            window_base.clamp(0., 1.)
        } else {
            0.
        };
        if window_base <= 0. {
            return self.native_underlay(below, visible);
        }
        fold_underlay(
            Some(window_base),
            self.underlay_steps(below, visible)
                .into_iter()
                .map(|(_, layer)| layer),
        )
    }

    /// The solid colour of the paint beneath a region drawn at `below`, and
    /// the bounds of the opaque quad it starts from, when an opaque quad
    /// covers the whole region and no native view is shown above that quad.
    /// Solid fills over the quad that cover the region are blended in. A quad
    /// painted as pieces, each clipped to part of it, counts once.
    pub fn paint_beneath(
        &self,
        below: DrawOrder,
        visible: Bounds<ScaledPixels>,
    ) -> Option<(Rgba, Bounds<ScaledPixels>)> {
        if visible.is_empty() {
            return None;
        }
        let mut fills: Vec<Fill> = Vec::new();
        for quad in self.quads.iter().filter(|quad| {
            quad.order <= below
                && !is_invisible(quad)
                && clipped(quad.bounds, quad.content_mask.bounds).intersects(&visible)
        }) {
            match fills.iter_mut().find(|fill| {
                fill.order == quad.order
                    && fill.quad.bounds == quad.bounds
                    && fill.quad.background == quad.background
            }) {
                Some(fill) => {
                    fill.masks.push(quad.content_mask.bounds);
                    fill.radii = widest(fill.radii, quad.corner_radii);
                }
                None => fills.push(Fill {
                    order: quad.order,
                    quad,
                    radii: quad.corner_radii,
                    masks: vec![quad.content_mask.bounds],
                }),
            }
        }
        fills.retain(|fill| {
            rounded_contains(fill.quad.bounds, fill.radii, visible)
                && covered_by(visible, &fill.masks)
        });
        fills.sort_by_key(|fill| fill.order);
        let base = fills.iter().rposition(|fill| {
            fill.quad.background.tag == BackgroundTag::Solid && fill.quad.background.solid.a >= 1.
        })?;
        let Fill {
            order: start_order,
            quad: start,
            masks,
            ..
        } = &fills[base];
        let shown_over = self
            .natives_beneath(Some(below), visible)
            .iter()
            .any(|(order, _)| order >= start_order);
        if shown_over {
            return None;
        }
        let mut color = Rgba::from(start.background.as_solid()?);
        for fill in &fills[base + 1..] {
            color = color.blend(Rgba::from(fill.quad.background.as_solid()?));
        }
        color.a = 1.;
        let shown = masks
            .iter()
            .fold(None::<Bounds<ScaledPixels>>, |union, mask| {
                Some(union.map_or(*mask, |union| union.union(mask)))
            })
            .map_or(start.bounds, |union| clipped(start.bounds, union));
        Some((color, shown))
    }

    pub(super) fn underlay_steps(
        &self,
        below: Option<DrawOrder>,
        visible: Bounds<ScaledPixels>,
    ) -> Vec<(DrawOrder, Layer)> {
        let mut layers = self.natives_beneath(below, visible);
        let paints_beneath = |order: DrawOrder| below.is_none_or(|below| order <= below);
        let mut paint = |order: DrawOrder, bounds: Bounds<ScaledPixels>, covers: bool| {
            if paints_beneath(order) && bounds.intersects(&visible) {
                layers.push((order, Layer::Paint { covers }));
            }
        };
        for quad in &self.quads {
            if !is_invisible(quad) {
                paint(
                    quad.order,
                    clipped(quad.bounds, quad.content_mask.bounds),
                    covers(quad, visible),
                );
            }
        }
        for shadow in self
            .shadows
            .iter()
            .filter(|shadow| !paints_only_a_tail(shadow))
        {
            paint(
                shadow.order,
                clipped(shadow.bounds, shadow.content_mask.bounds),
                false,
            );
        }
        for path in &self.paths {
            paint(
                path.order,
                clipped(path.bounds, path.paint.content_mask.bounds),
                false,
            );
        }
        for underline in &self.underlines {
            paint(
                underline.order,
                clipped(underline.bounds, underline.content_mask.bounds),
                false,
            );
        }
        for sprite in &self.monochrome_sprites {
            let bounds = sprite.transformation.transform_bounds(sprite.bounds);
            paint(
                sprite.order,
                clipped(bounds, sprite.content_mask.bounds),
                false,
            );
        }
        for sprite in &self.subpixel_sprites {
            let bounds = sprite.transformation.transform_bounds(sprite.bounds);
            paint(
                sprite.order,
                clipped(bounds, sprite.content_mask.bounds),
                false,
            );
        }
        for sprite in &self.polychrome_sprites {
            paint(
                sprite.order,
                clipped(sprite.bounds, sprite.content_mask.bounds),
                false,
            );
        }
        for surface in &self.surfaces {
            paint(
                surface.order,
                clipped(surface.bounds, surface.content_mask.bounds),
                false,
            );
        }
        for group in self.groups.iter().filter(|group| group.alpha > 0.) {
            if group.content.borrow().paints_within(visible) {
                paint(group.order, group.bounds, false);
            }
        }
        layers.sort_by_key(|(order, layer)| (*order, matches!(layer, Layer::Native { .. })));
        layers
    }

    pub(super) fn queued_underlay_steps(&self, visible: Bounds<ScaledPixels>) -> Vec<Layer> {
        let mut steps = Vec::new();
        let beneath_open = self.layer_stack.last().map_or(0, |open| open + 1);
        let ranges = self
            .layers
            .iter()
            .take(beneath_open)
            .flat_map(|layer| layer.primitives.iter().cloned().flatten());
        for index in ranges {
            match &self.paint_operations[index] {
                PaintOperation::Primitive(Primitive::Quad(quad)) => {
                    if !is_invisible(quad)
                        && clipped(quad.bounds, quad.content_mask.bounds).intersects(&visible)
                    {
                        steps.push(Layer::Paint {
                            covers: covers(quad, visible),
                        });
                    }
                }
                PaintOperation::Primitive(Primitive::NativeView(view)) => {
                    let shown = clipped(view.bounds, view.content_mask.bounds);
                    if unit(view.opacity) > 0. && shown.intersects(&visible) {
                        steps.push(Layer::Native {
                            alpha: unit(view.opacity),
                            covers: encloses(shown, visible),
                        });
                    }
                }
                PaintOperation::Primitive(Primitive::Group(group)) => {
                    if group.alpha > 0. {
                        steps.extend(group_native_steps(&group.natives, visible));
                        if group.content.borrow().paints_within(visible) {
                            steps.push(Layer::Paint { covers: false });
                        }
                    }
                }
                PaintOperation::Primitive(Primitive::Shadow(shadow))
                    if paints_only_a_tail(shadow) => {}
                PaintOperation::Primitive(primitive) => {
                    if primitive.clipped_bounds().intersects(&visible) {
                        steps.push(Layer::Paint { covers: false });
                    }
                }
                PaintOperation::LiquidGlass(region) => {
                    if unit(region.alpha) > 0. && region.visible_bounds().intersects(&visible) {
                        steps.push(Layer::Native {
                            alpha: unit(region.alpha),
                            covers: region.shape_encloses(visible),
                        });
                    }
                }
                PaintOperation::VisualEffect(region) => {
                    if unit(region.alpha) > 0. && region.visible_bounds().intersects(&visible) {
                        steps.push(Layer::Native {
                            alpha: unit(region.alpha),
                            covers: region.shape_encloses(visible),
                        });
                    }
                }
                PaintOperation::StartLayer
                | PaintOperation::EndLayer
                | PaintOperation::StartGroup(_)
                | PaintOperation::EndGroup => {}
            }
        }
        steps
    }
}

impl Scene {
    pub(super) fn paints_within(&self, visible: Bounds<ScaledPixels>) -> bool {
        let shows = |bounds: Bounds<ScaledPixels>, mask: Bounds<ScaledPixels>| {
            clipped(bounds, mask).intersects(&visible)
        };
        self.quads
            .iter()
            .any(|quad| !is_invisible(quad) && shows(quad.bounds, quad.content_mask.bounds))
            || self
                .shadows
                .iter()
                .any(|shadow| shows(shadow.bounds, shadow.content_mask.bounds))
            || self
                .paths
                .iter()
                .any(|path| shows(path.bounds, path.paint.content_mask.bounds))
            || self
                .underlines
                .iter()
                .any(|underline| shows(underline.bounds, underline.content_mask.bounds))
            || self.monochrome_sprites.iter().any(|sprite| {
                let drawn = if sprite.animation == super::SpriteAnimationId::NONE {
                    sprite.transformation.transform_bounds(sprite.bounds)
                } else {
                    sprite.content_mask.bounds
                };
                shows(drawn, sprite.content_mask.bounds)
            })
            || self.subpixel_sprites.iter().any(|sprite| {
                shows(
                    sprite.transformation.transform_bounds(sprite.bounds),
                    sprite.content_mask.bounds,
                )
            })
            || self
                .polychrome_sprites
                .iter()
                .any(|sprite| shows(sprite.bounds, sprite.content_mask.bounds))
            || self
                .surfaces
                .iter()
                .any(|surface| shows(surface.bounds, surface.content_mask.bounds))
            || self
                .groups
                .iter()
                .any(|group| group.alpha > 0. && group.content.borrow().paints_within(visible))
    }
}

fn group_native_steps(natives: &[GroupNative], visible: Bounds<ScaledPixels>) -> Vec<Layer> {
    natives
        .iter()
        .filter_map(|native| {
            let (alpha, shown, covers) = match native {
                GroupNative::Glass(region) => (
                    region.alpha,
                    region.visible_bounds(),
                    region.shape_encloses(visible),
                ),
                GroupNative::Effect(region) => (
                    region.alpha,
                    region.visible_bounds(),
                    region.shape_encloses(visible),
                ),
                GroupNative::View(view) => {
                    let shown = clipped(view.bounds, view.content_mask.bounds);
                    (view.opacity, shown, encloses(shown, visible))
                }
            };
            (unit(alpha) > 0. && shown.intersects(&visible)).then_some(Layer::Native {
                alpha: unit(alpha),
                covers,
            })
        })
        .collect()
}

pub(super) fn fold_underlay(
    start: Option<f32>,
    steps: impl IntoIterator<Item = Layer>,
) -> Option<f32> {
    steps
        .into_iter()
        .fold(start, |beneath: Option<f32>, layer| {
            match (layer, beneath) {
                (Layer::Paint { covers: true }, _) => Some(0.),
                (
                    Layer::Native {
                        alpha,
                        covers: true,
                    },
                    Some(beneath),
                ) => Some(alpha + beneath * (1. - alpha)),
                (
                    Layer::Native {
                        alpha,
                        covers: true,
                    },
                    None,
                ) if alpha >= 1. => Some(1.),
                (Layer::Paint { covers: false }, Some(beneath)) if beneath <= 0. => Some(0.),
                _ => None,
            }
        })
}

impl Scene {
    fn natives_beneath(
        &self,
        below: Option<DrawOrder>,
        visible: Bounds<ScaledPixels>,
    ) -> Vec<(DrawOrder, Layer)> {
        let beneath = |order: DrawOrder| below.is_none_or(|below| order < below);
        let attached = self.attached_native_views().map(|view| {
            let shown = clipped(view.bounds, view.content_mask.bounds);
            (view.order, view.opacity, shown, encloses(shown, visible))
        });
        let glass = self.liquid_glass_regions.iter().map(|region| {
            let covers = region.shape_encloses(visible);
            (region.order, region.alpha, region.visible_bounds(), covers)
        });
        let effects = self.visual_effect_regions.iter().map(|region| {
            let covers = region.shape_encloses(visible);
            (region.order, region.alpha, region.visible_bounds(), covers)
        });
        attached
            .chain(glass)
            .chain(effects)
            .filter(|(order, alpha, shown, _)| {
                beneath(*order) && unit(*alpha) > 0. && shown.intersects(&visible)
            })
            .map(|(order, alpha, _, covers)| {
                (
                    order,
                    Layer::Native {
                        alpha: unit(alpha),
                        covers,
                    },
                )
            })
            .collect()
    }
}

impl LiquidGlassRegion {
    fn shape_encloses(&self, visible: Bounds<ScaledPixels>) -> bool {
        self.triangle.is_none()
            && encloses(self.content_mask, visible)
            && rounded_contains(self.bounds, Corners::all(self.corner_radius), visible)
    }
}

impl VisualEffectRegion {
    fn shape_encloses(&self, visible: Bounds<ScaledPixels>) -> bool {
        self.triangle.is_none()
            && encloses(self.content_mask, visible)
            && rounded_contains(self.bounds, self.corner_radii, visible)
    }
}

fn encloses(outer: Bounds<ScaledPixels>, inner: Bounds<ScaledPixels>) -> bool {
    outer.left() <= inner.left()
        && outer.top() <= inner.top()
        && inner.right() <= outer.right()
        && inner.bottom() <= outer.bottom()
}

struct Fill<'a> {
    order: DrawOrder,
    quad: &'a Quad,
    radii: Corners<ScaledPixels>,
    masks: Vec<Bounds<ScaledPixels>>,
}

fn widest(a: Corners<ScaledPixels>, b: Corners<ScaledPixels>) -> Corners<ScaledPixels> {
    Corners {
        top_left: a.top_left.max(b.top_left),
        top_right: a.top_right.max(b.top_right),
        bottom_right: a.bottom_right.max(b.bottom_right),
        bottom_left: a.bottom_left.max(b.bottom_left),
    }
}

fn covered_by(target: Bounds<ScaledPixels>, pieces: &[Bounds<ScaledPixels>]) -> bool {
    let mut left = vec![target];
    for piece in pieces {
        left = left
            .into_iter()
            .flat_map(|rest| outside(rest, *piece))
            .collect();
        if left.is_empty() {
            return true;
        }
    }
    left.iter()
        .all(|rest| rest.size.width.0 < 0.5 || rest.size.height.0 < 0.5)
}

fn outside(rest: Bounds<ScaledPixels>, cut: Bounds<ScaledPixels>) -> Vec<Bounds<ScaledPixels>> {
    let overlap = rest.intersect(&cut);
    if overlap.is_empty() {
        return vec![rest];
    }
    let (left, top, right, bottom) = (rest.left(), rest.top(), rest.right(), rest.bottom());
    let side = |x0: ScaledPixels, y0: ScaledPixels, x1: ScaledPixels, y1: ScaledPixels| {
        Bounds::from_corners(point(x0, y0), point(x1, y1))
    };
    [
        side(left, top, right, overlap.top()),
        side(left, overlap.bottom(), right, bottom),
        side(left, overlap.top(), overlap.left(), overlap.bottom()),
        side(overlap.right(), overlap.top(), right, overlap.bottom()),
    ]
    .into_iter()
    .filter(|piece| !piece.is_empty())
    .collect()
}

fn paints_only_a_tail(shadow: &Shadow) -> bool {
    shadow.knocked_out_box().is_some()
}

fn clipped(bounds: Bounds<ScaledPixels>, mask: Bounds<ScaledPixels>) -> Bounds<ScaledPixels> {
    bounds.intersect(&mask)
}

fn is_invisible(quad: &Quad) -> bool {
    let border = quad.border_widths;
    let no_border = quad.border_color.is_transparent()
        || [border.top, border.right, border.bottom, border.left]
            .iter()
            .all(|width| width.0 <= 0.);
    quad.background.is_transparent() && no_border
}

fn covers(quad: &Quad, visible: Bounds<ScaledPixels>) -> bool {
    quad.background.tag == BackgroundTag::Solid
        && quad.background.solid.a >= 1.
        && encloses(quad.content_mask.bounds, visible)
        && rounded_contains(quad.bounds, quad.corner_radii, visible)
}

fn rounded_contains(
    shape: Bounds<ScaledPixels>,
    radii: Corners<ScaledPixels>,
    inner: Bounds<ScaledPixels>,
) -> bool {
    encloses(shape, inner)
        && [
            inner.origin,
            point(inner.right(), inner.top()),
            point(inner.right(), inner.bottom()),
            point(inner.left(), inner.bottom()),
        ]
        .into_iter()
        .all(|corner| rounded_contains_point(shape, radii, corner))
}

fn rounded_contains_point(
    shape: Bounds<ScaledPixels>,
    radii: Corners<ScaledPixels>,
    at: Point<ScaledPixels>,
) -> bool {
    let (left, top, right, bottom) = (
        shape.left().0,
        shape.top().0,
        shape.right().0,
        shape.bottom().0,
    );
    let (x, y) = (at.x.0, at.y.0);
    [
        (
            radii.top_left.0,
            left + radii.top_left.0,
            top + radii.top_left.0,
            x < left + radii.top_left.0 && y < top + radii.top_left.0,
        ),
        (
            radii.top_right.0,
            right - radii.top_right.0,
            top + radii.top_right.0,
            x > right - radii.top_right.0 && y < top + radii.top_right.0,
        ),
        (
            radii.bottom_right.0,
            right - radii.bottom_right.0,
            bottom - radii.bottom_right.0,
            x > right - radii.bottom_right.0 && y > bottom - radii.bottom_right.0,
        ),
        (
            radii.bottom_left.0,
            left + radii.bottom_left.0,
            bottom - radii.bottom_left.0,
            x < left + radii.bottom_left.0 && y > bottom - radii.bottom_left.0,
        ),
    ]
    .into_iter()
    .all(|(radius, center_x, center_y, in_corner)| {
        !in_corner || (x - center_x).powi(2) + (y - center_y).powi(2) <= radius * radius
    })
}

fn unit(value: f32) -> f32 {
    if value.is_nan() {
        1.
    } else {
        value.clamp(0., 1.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BorderStyle, ContentMask, Edges, Hsla, LiquidGlassRegion, LiquidGlassStyle, hsla, size,
        transparent_black,
    };

    fn bounds(x: f32, width: f32) -> Bounds<ScaledPixels> {
        Bounds {
            origin: point(ScaledPixels(x), ScaledPixels(0.)),
            size: size(ScaledPixels(width), ScaledPixels(100.)),
        }
    }

    fn quad(at: Bounds<ScaledPixels>, color: Hsla) -> Quad {
        Quad {
            order: 0,
            border_style: BorderStyle::Solid,
            bounds: at,
            content_mask: ContentMask {
                bounds: bounds(-1000., 4000.),
            },
            background: color.into(),
            border_color: transparent_black(),
            corner_radii: Corners::default(),
            border_widths: Edges::default(),
        }
    }

    fn glass(id: u64, at: Bounds<ScaledPixels>, alpha: f32) -> LiquidGlassRegion {
        LiquidGlassRegion {
            id,
            order: 0,
            bounds: at,
            content_mask: bounds(-1000., 4000.),
            corner_radius: ScaledPixels(0.),
            tint: None,
            style: LiquidGlassStyle::Regular,
            group_id: None,
            alpha,
            triangle: None,
        }
    }

    fn underlay_of_last(scene: &Scene) -> Option<f32> {
        let region = scene.liquid_glass_regions.last().unwrap();
        scene.native_underlay(Some(region.order), region.visible_bounds())
    }

    #[test]
    fn an_opaque_quad_hides_an_earlier_partial_material_in_a_layer_and_on_replay() {
        let mut scene = Scene::default();
        let target = bounds(60., 100.);
        let first = glass(1, bounds(0., 80.), 1.);
        scene.insert_liquid_glass(first);
        scene.insert_primitive(quad(target, hsla(0., 0., 0., 1.)));
        let begin = scene.len();
        scene.push_layer();
        scene.insert_liquid_glass_with_fallback(
            glass(2, target, 0.5),
            vec![quad(target, hsla(0., 0., 1., 0.5)).into()],
        );
        scene.pop_layer();
        let mut replayed = Scene::default();
        replayed.insert_liquid_glass(first);
        replayed.insert_primitive(quad(target, hsla(0., 0., 0., 1.)));
        replayed.replay(begin..scene.len(), &scene);
        assert_eq!(underlay_of_last(&scene), Some(0.));
        assert_eq!(underlay_of_last(&replayed), Some(0.));
        assert_eq!(scene.liquid_glass_regions.len(), 2);
        assert_eq!(replayed.liquid_glass_regions.len(), 2);
        assert_eq!(scene.quads.len(), 1);
        assert_eq!(replayed.quads.len(), 1);
    }

    #[test]
    fn replay_weighs_the_underlay_again_and_uses_the_stored_frost() {
        let mut scene = Scene::default();
        let target = bounds(60., 100.);
        let first = glass(1, bounds(0., 80.), 1.);
        scene.insert_liquid_glass(first);
        let begin = scene.len();
        scene.push_layer();
        scene.insert_liquid_glass_with_fallback(
            glass(2, target, 0.5),
            vec![quad(target, hsla(0., 0., 1., 0.5)).into()],
        );
        scene.pop_layer();
        assert_eq!(scene.liquid_glass_regions.len(), 1);
        assert_eq!(scene.quads.len(), 1);
        let mut uncovered = Scene::default();
        uncovered.replay(begin..scene.len(), &scene);
        assert_eq!(uncovered.liquid_glass_regions.len(), 1);
        assert!(uncovered.quads.is_empty());
        let mut covered = Scene::default();
        covered.insert_liquid_glass(first);
        covered.replay(0..uncovered.len(), &uncovered);
        assert_eq!(covered.liquid_glass_regions.len(), 1);
        assert_eq!(covered.quads.len(), 1);
    }

    fn shadow_around(at: Bounds<ScaledPixels>, knocked_out: bool) -> Shadow {
        Shadow {
            order: 0,
            blur_radius: ScaledPixels(8.),
            bounds: Bounds {
                origin: point(
                    at.origin.x - ScaledPixels(24.),
                    at.origin.y - ScaledPixels(24.),
                ),
                size: size(
                    at.size.width + ScaledPixels(48.),
                    at.size.height + ScaledPixels(48.),
                ),
            },
            corner_radii: Corners::default(),
            content_mask: ContentMask {
                bounds: bounds(-1000., 4000.),
            },
            color: hsla(0., 0., 0., 0.2),
            shape_bounds: at,
            shape_corner_radii: Corners::default(),
            inset: false.into(),
            knockout: if knocked_out {
                Shadow::knockout_from_shape(point(ScaledPixels(0.), ScaledPixels(0.)))
            } else {
                0
            },
        }
    }

    #[test]
    fn an_outside_only_shadow_leaves_glass_over_a_material_native() {
        for (knocked_out, expected) in [(true, Some(1.)), (false, None)] {
            let mut scene = Scene::default();
            scene.insert_liquid_glass(glass(1, bounds(0., 400.), 1.));
            let left = bounds(20., 100.);
            let right = bounds(130., 100.);
            scene.insert_primitive(shadow_around(left, knocked_out));
            scene.insert_primitive(shadow_around(right, knocked_out));
            let alpha = 0.5;
            scene.insert_liquid_glass_with_fallback(
                glass(2, left, alpha),
                vec![quad(left, hsla(0., 0., 1., 0.5)).into()],
            );
            scene.insert_liquid_glass_with_fallback(
                glass(3, right, alpha),
                vec![quad(right, hsla(0., 0., 1., 0.5)).into()],
            );
            scene.finish();
            let native = scene.liquid_glass_regions.len() - 1;
            if knocked_out {
                assert_eq!(native, 2, "both tiles stay native glass");
                assert!(scene.quads.is_empty(), "no frost is painted");
            } else {
                assert_eq!(native, 0, "a shadow under the box mixes the coverage");
            }
            let left_order = scene
                .liquid_glass_regions
                .iter()
                .find(|region| region.id == 2)
                .map(|region| region.order);
            if let Some(order) = left_order {
                assert_eq!(scene.native_underlay(Some(order), left), expected);
            }
        }
    }

    #[test]
    fn glass_on_an_opaque_card_reads_the_card_colour_beneath_it() {
        let card = hsla(0., 0., 0.17, 1.);
        let card_bounds = bounds(0., 400.);
        let chip = bounds(40., 100.);
        let mut scene = Scene::default();
        scene.insert_primitive(quad(card_bounds, card));
        scene.insert_primitive(quad(chip, hsla(0., 0., 1., 0.)));
        scene.insert_liquid_glass(glass(1, chip, 0.5));
        let off_card = bounds(500., 100.);
        scene.insert_liquid_glass(glass(2, off_card, 0.5));
        scene.finish();
        let order = |id: u64| {
            scene
                .liquid_glass_regions
                .iter()
                .find(|region| region.id == id)
                .unwrap()
                .order
        };
        let (color, under) = scene.paint_beneath(order(1), chip).expect("the card");
        let expected = Rgba::from(card);
        assert!((color.r - expected.r).abs() < 1e-4 && (color.g - expected.g).abs() < 1e-4);
        assert_eq!(color.a, 1.);
        assert_eq!(under, card_bounds);
        assert_eq!(scene.paint_beneath(order(2), off_card), None);

        let mut tinted = Scene::default();
        tinted.insert_primitive(quad(card_bounds, card));
        tinted.insert_primitive(quad(bounds(20., 200.), hsla(0., 0., 1., 0.5)));
        tinted.insert_liquid_glass(glass(1, chip, 0.5));
        tinted.finish();
        let order = tinted.liquid_glass_regions[0].order;
        let (color, _) = tinted.paint_beneath(order, chip).expect("the card");
        let blended = Rgba::from(card).blend(Rgba::from(hsla(0., 0., 1., 0.5)));
        assert!((color.r - blended.r).abs() < 1e-4);

        let mut lifted = Scene::default();
        lifted.insert_primitive(quad(card_bounds, card));
        lifted.insert_liquid_glass(glass(1, bounds(0., 400.), 1.));
        lifted.insert_liquid_glass(glass(2, chip, 0.5));
        lifted.finish();
        let order = lifted
            .liquid_glass_regions
            .iter()
            .find(|region| region.id == 2)
            .unwrap()
            .order;
        assert_eq!(lifted.paint_beneath(order, chip), None);
    }

    #[test]
    fn a_fully_opaque_material_over_unknown_coverage_is_known_again() {
        let mut scene = Scene::default();
        scene.insert_liquid_glass(glass(1, bounds(0., 80.), 1.));
        scene.insert_liquid_glass(glass(2, bounds(60., 100.), 1.));
        scene.insert_liquid_glass(glass(3, bounds(60., 100.), 0.5));
        scene.finish();
        assert_eq!(underlay_of_last(&scene), Some(1.));
    }

    #[test]
    fn a_triangle_never_counts_as_covering_the_region_above_it() {
        let mut scene = Scene::default();
        let mut caret = glass(1, bounds(0., 400.), 1.);
        caret.triangle = Some([[0., 1.], [0.5, 0.], [1., 1.]]);
        scene.insert_liquid_glass(caret);
        scene.insert_liquid_glass(glass(2, bounds(0., 40.), 0.5));
        scene.finish();
        assert_eq!(
            underlay_of_last(&scene),
            None,
            "the corner above lies outside the triangle beneath it"
        );
    }

    #[test]
    fn coverage_beneath_is_exact_when_every_material_beneath_covers_the_region() {
        let mut scene = Scene::default();
        scene.insert_primitive(quad(bounds(0., 400.), hsla(0., 0., 0., 1.)));
        scene.insert_liquid_glass(glass(1, bounds(0., 400.), 0.4));
        scene.insert_liquid_glass(glass(2, bounds(100., 200.), 0.5));
        scene.finish();
        assert_eq!(underlay_of_last(&scene), Some(0.4));
    }

    #[test]
    fn coverage_beneath_is_unknown_for_a_material_that_partly_overlaps() {
        let mut scene = Scene::default();
        scene.insert_liquid_glass(glass(1, bounds(0., 80.), 1.));
        scene.insert_liquid_glass(glass(2, bounds(60., 100.), 0.5));
        scene.finish();
        assert_eq!(underlay_of_last(&scene), None);
    }

    #[test]
    fn opaque_paint_between_hides_the_materials_beneath_and_other_paint_mixes() {
        let mut scene = Scene::default();
        scene.insert_liquid_glass(glass(1, bounds(0., 80.), 1.));
        scene.insert_primitive(quad(bounds(0., 80.), hsla(0., 0., 0., 1.)));
        scene.insert_liquid_glass(glass(2, bounds(0., 80.), 0.5));
        scene.finish();
        assert_eq!(underlay_of_last(&scene), Some(0.));

        let mut scene = Scene::default();
        scene.insert_liquid_glass(glass(1, bounds(0., 80.), 1.));
        scene.insert_primitive(quad(bounds(10., 20.), hsla(0., 0., 0., 1.)));
        scene.insert_liquid_glass(glass(2, bounds(0., 80.), 0.5));
        scene.finish();
        assert_eq!(underlay_of_last(&scene), None);
    }

    #[test]
    fn paint_and_materials_beside_or_under_nothing_leave_the_coverage_alone() {
        let mut scene = Scene::default();
        scene.insert_primitive(quad(bounds(0., 30.), hsla(0., 0., 0., 0.5)));
        scene.insert_liquid_glass(glass(1, bounds(500., 80.), 1.));
        scene.insert_liquid_glass(glass(2, bounds(0., 80.), 0.5));
        scene.finish();
        assert_eq!(underlay_of_last(&scene), Some(0.));
    }

    #[test]
    fn a_rounded_material_covers_only_what_its_corners_leave() {
        let shape = bounds(0., 100.);
        let radii = Corners::all(ScaledPixels(20.));
        assert!(rounded_contains(
            shape,
            radii,
            Bounds {
                origin: point(ScaledPixels(10.), ScaledPixels(10.)),
                size: size(ScaledPixels(80.), ScaledPixels(80.)),
            }
        ));
        assert!(!rounded_contains(
            shape,
            radii,
            Bounds {
                origin: point(ScaledPixels(1.), ScaledPixels(1.)),
                size: size(ScaledPixels(98.), ScaledPixels(98.)),
            }
        ));
    }

    fn over_window_beneath_last(scene: &Scene, window_base: f32) -> Option<f32> {
        let region = scene.liquid_glass_regions.last().unwrap();
        scene.native_underlay_over(window_base, Some(region.order), region.visible_bounds())
    }

    #[test]
    fn a_bare_transparent_window_counts_as_native_beneath_its_glass() {
        let mut scene = Scene::default();
        scene.insert_liquid_glass(glass(1, bounds(60., 100.), 0.5));
        scene.finish();
        assert_eq!(underlay_of_last(&scene), Some(0.));
        assert_eq!(over_window_beneath_last(&scene, 0.), Some(0.));
        assert_eq!(over_window_beneath_last(&scene, 1.), Some(1.));
        assert_eq!(over_window_beneath_last(&scene, f32::NAN), Some(0.));
    }

    #[test]
    fn opaque_paint_over_a_transparent_window_hides_the_window_beneath_glass() {
        let mut scene = Scene::default();
        scene.insert_primitive(quad(bounds(0., 400.), hsla(0., 0., 0., 1.)));
        scene.insert_liquid_glass(glass(1, bounds(60., 100.), 0.5));
        scene.finish();
        assert_eq!(over_window_beneath_last(&scene, 1.), Some(0.));
        assert_eq!(
            over_window_beneath_last(&scene, 0.),
            underlay_of_last(&scene)
        );
    }

    #[test]
    fn a_window_base_of_zero_matches_native_underlay_everywhere() {
        let mut scene = Scene::default();
        scene.insert_liquid_glass(glass(1, bounds(0., 80.), 1.));
        scene.insert_primitive(quad(bounds(40., 60.), hsla(0., 0., 0., 0.4)));
        scene.insert_liquid_glass(glass(2, bounds(60., 100.), 0.5));
        scene.finish();
        assert_eq!(
            over_window_beneath_last(&scene, 0.),
            underlay_of_last(&scene)
        );
    }
}
