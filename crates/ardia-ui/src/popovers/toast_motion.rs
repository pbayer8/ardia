use gpui::{Bounds, Hsla, PathBuilder, Pixels, Point, Window, point, px};

use crate::primitives::tokens::Curve;

pub const ARRIVE_MS: f32 = 240.0;
pub const ARRIVE_FADE_MS: f32 = 100.0;
pub const ARRIVE_DROP: f32 = 22.0;
pub const LEAVE_MS: i64 = 100;
pub const LEAVE_RISE: f32 = 22.0;

pub const COPIED_CIRCLE_AT: f32 = 180.0;
pub const COPIED_CIRCLE_MS: f32 = 120.0;
pub const COPIED_DOTS_AT: f32 = 380.0;
pub const COPIED_DOTS_MS: f32 = 220.0;
pub const COPIED_CHECK_AT: f32 = 430.0;
pub const COPIED_CHECK_MS: f32 = 170.0;
pub const COPIED_DOTS: usize = 8;
pub const COPIED_SETTLED: f32 = 640.0;

pub const NEW_TAB_OUTLINE_AT: f32 = 80.0;
pub const NEW_TAB_OUTLINE_MS: f32 = 230.0;
pub const NEW_TAB_BADGE_AT: f32 = 430.0;
pub const NEW_TAB_BADGE_MS: f32 = 80.0;
pub const NEW_TAB_SPARKLES: usize = 7;
pub const NEW_TAB_SPARKLE_MS: f32 = 290.0;
pub const NEW_TAB_SETTLED: f32 = 800.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub opacity: f32,
    pub dy: f32,
}

impl Pose {
    pub const REST: Pose = Pose {
        opacity: 1.0,
        dy: 0.0,
    };
}

fn progress(ms: f32, from: f32, span: f32) -> f32 {
    ((ms - from) / span).clamp(0.0, 1.0)
}

fn ease_out_quart(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(4)
}

fn ease_in_cubic(t: f32) -> f32 {
    t.clamp(0.0, 1.0).powi(3)
}

pub fn arrive(age_ms: f32) -> Pose {
    Pose {
        opacity: Curve::Enter.ease(progress(age_ms, 0.0, ARRIVE_FADE_MS)),
        dy: -ARRIVE_DROP * (1.0 - ease_out_quart(progress(age_ms, 0.0, ARRIVE_MS))),
    }
}

pub fn leave(since_deadline_ms: f32) -> Pose {
    let t = progress(since_deadline_ms, 0.0, LEAVE_MS as f32);
    Pose {
        opacity: 1.0 - t,
        dy: -LEAVE_RISE * ease_in_cubic(t),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconMotion {
    Copied,
    NewTab,
}

impl IconMotion {
    pub fn settled_ms(self) -> f32 {
        match self {
            IconMotion::Copied => COPIED_SETTLED,
            IconMotion::NewTab => NEW_TAB_SETTLED,
        }
    }

    pub fn running(self, age_ms: f32) -> bool {
        age_ms < self.settled_ms()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CopiedFrame {
    pub circle: f32,
    pub check: f32,
    pub dots_out: f32,
    pub dots_alpha: f32,
}

pub fn copied_frame(age_ms: f32) -> CopiedFrame {
    let circle = ease_out_quart(progress(age_ms, COPIED_CIRCLE_AT, COPIED_CIRCLE_MS));
    let check = Curve::Move.ease(progress(age_ms, COPIED_CHECK_AT, COPIED_CHECK_MS));
    let burst = progress(age_ms, COPIED_DOTS_AT, COPIED_DOTS_MS);
    CopiedFrame {
        circle,
        check,
        dots_out: Curve::Enter.ease(burst),
        dots_alpha: burst_alpha(burst),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NewTabFrame {
    pub outline: f32,
    pub badge: f32,
    pub sparkles_out: f32,
    pub sparkles_alpha: f32,
}

pub fn new_tab_frame(age_ms: f32) -> NewTabFrame {
    let sparkle = progress(
        age_ms,
        NEW_TAB_BADGE_AT + NEW_TAB_BADGE_MS,
        NEW_TAB_SPARKLE_MS,
    );
    NewTabFrame {
        outline: Curve::Move.ease(progress(age_ms, NEW_TAB_OUTLINE_AT, NEW_TAB_OUTLINE_MS)),
        badge: ease_out_quart(progress(age_ms, NEW_TAB_BADGE_AT, NEW_TAB_BADGE_MS)),
        sparkles_out: Curve::Enter.ease(sparkle),
        sparkles_alpha: burst_alpha(sparkle),
    }
}

fn burst_alpha(t: f32) -> f32 {
    if t <= 0.0 || t >= 1.0 {
        return 0.0;
    }
    (1.0 - Curve::Exit.ease(t)) * (t * 6.0).min(1.0)
}

pub type Polyline = Vec<(f32, f32)>;

pub fn partial(points: &[(f32, f32)], fraction: f32) -> Polyline {
    let lengths: Vec<f32> = points
        .windows(2)
        .map(|pair| (pair[1].0 - pair[0].0).hypot(pair[1].1 - pair[0].1))
        .collect();
    let total: f32 = lengths.iter().sum();
    let mut left = total * fraction.clamp(0.0, 1.0);
    let mut out = Vec::with_capacity(points.len());
    let Some(first) = points.first() else {
        return out;
    };
    out.push(*first);
    for (pair, length) in points.windows(2).zip(lengths) {
        if left <= 0.0 {
            break;
        }
        if length <= left {
            out.push(pair[1]);
            left -= length;
        } else {
            let t = left / length;
            out.push((
                pair[0].0 + (pair[1].0 - pair[0].0) * t,
                pair[0].1 + (pair[1].1 - pair[0].1) * t,
            ));
            break;
        }
    }
    out
}

pub const COPIED_DISC: &str = "circle.fill";
pub const CHECK: [(f32, f32); 3] = [(-0.193, 0.027), (-0.063, 0.207), (0.18, -0.18)];
const CHECK_HOLE_X: (f32, f32) = (-0.25, 0.25);

pub fn copied_sweep(point: f32, size: f32, check: f32) -> f32 {
    let (from, to) = CHECK_HOLE_X;
    let start = CHECK[0].0;
    let end = CHECK[CHECK.len() - 1].0;
    let tip = partial(&CHECK, check).last().map_or(start, |tip| tip.0);
    let along = ((tip - start) / (end - start)).clamp(0.0, 1.0);
    size / 2.0 + point * (from + (to - from) * along)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Region {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Region {
    pub fn span(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Region {
            x: left,
            y: top,
            w: (right - left).max(0.0),
            h: (bottom - top).max(0.0),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }

    pub fn snapped(self, unit: f32) -> Self {
        let snap = |value: f32| (value * unit).round() / unit;
        Region::span(
            snap(self.x),
            snap(self.y),
            snap(self.x + self.w),
            snap(self.y + self.h),
        )
    }
}

const SYMBOL_RASTER_POINT: f32 = 150.0;
const NEW_TAB_IMAGE: (f32, f32) = (193.0, 180.0);
const NEW_TAB_FRONT: (f32, f32, f32, f32) = (51.0, 48.0, 178.0, 171.0);
const NEW_TAB_RING: f32 = 22.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NewTabRegions {
    size: f32,
    point: f32,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    ring: f32,
}

impl NewTabRegions {
    pub fn new(point: f32, size: f32) -> Self {
        let unit = point / SYMBOL_RASTER_POINT;
        let (wide, high) = NEW_TAB_IMAGE;
        let x0 = (size - wide * unit) / 2.0;
        let y0 = (size - high * unit) / 2.0;
        let (left, top, right, bottom) = NEW_TAB_FRONT;
        NewTabRegions {
            size,
            point,
            left: x0 + left * unit,
            top: y0 + top * unit,
            right: x0 + right * unit,
            bottom: y0 + bottom * unit,
            ring: NEW_TAB_RING * unit,
        }
    }

    pub fn outline(&self, fraction: f32) -> Vec<Region> {
        let (l, t, r, b, s) = (self.left, self.top, self.right, self.bottom, self.ring);
        let fraction = fraction.clamp(0.0, 1.0);
        let mid = (l + r) / 2.0;
        let half = mid - l;
        let side = b - s - t;
        let top_run = r - l - 2.0 * s;
        let clockwise = fraction * (half + side);
        let counter = fraction * (half + side + top_run);
        let mut out = vec![
            Region::span(mid, b - s, mid + clockwise.min(half), b),
            Region::span(mid - counter.min(half), b - s, mid, b),
            Region::span(r - s, b - s - (clockwise - half).clamp(0.0, side), r, b - s),
            Region::span(l, b - s - (counter - half).clamp(0.0, side), l + s, b - s),
            Region::span(
                l + s,
                t,
                l + s + (counter - half - side).clamp(0.0, top_run),
                t + s,
            ),
        ];
        out.retain(|region| !region.is_empty());
        out
    }

    pub fn inside(&self) -> Region {
        let s = self.ring;
        Region::span(self.left + s, self.top + s, self.right - s, self.bottom - s)
    }

    pub fn behind(&self) -> Vec<Region> {
        let z = self.size;
        vec![
            Region::span(0.0, 0.0, z, self.top),
            Region::span(0.0, self.top, self.left, z),
            Region::span(self.right, self.top, z, z),
            Region::span(self.left, self.bottom, self.right, z),
        ]
    }

    pub fn sparkle_centre(&self) -> (f32, f32) {
        let half = self.size / 2.0;
        (
            (self.right - self.ring / 2.0 - half) / self.point,
            (self.top + self.ring / 2.0 - half) / self.point,
        )
    }
}

pub struct Canvas {
    pub centre: Point<Pixels>,
    pub unit: f32,
}

impl Canvas {
    pub fn new(bounds: Bounds<Pixels>, point_size: f32, box_size: f32) -> Self {
        let scale = f32::from(bounds.size.width) / box_size;
        Canvas {
            centre: bounds.center(),
            unit: point_size * scale,
        }
    }

    fn at(&self, (x, y): (f32, f32)) -> Point<Pixels> {
        point(
            self.centre.x + px(x * self.unit),
            self.centre.y + px(y * self.unit),
        )
    }

    fn disc(&self, window: &mut Window, centre: (f32, f32), radius: f32, color: Hsla) {
        if radius <= 0.0 || color.a <= 0.0 {
            return;
        }
        let r = radius * self.unit;
        let middle = self.at(centre);
        let mut path = PathBuilder::fill();
        path.move_to(point(middle.x + px(r), middle.y));
        path.arc_to(
            point(px(r), px(r)),
            px(0.0),
            false,
            true,
            point(middle.x - px(r), middle.y),
        );
        path.arc_to(
            point(px(r), px(r)),
            px(0.0),
            false,
            true,
            point(middle.x + px(r), middle.y),
        );
        path.close();
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }

    fn ring(&self, window: &mut Window, centre: (f32, f32), count: usize, at: Ring, color: Hsla) {
        if at.alpha <= 0.0 {
            return;
        }
        for index in 0..count {
            let angle = at.from_angle
                + (at.to_angle - at.from_angle) * index as f32 / (count.max(2) - 1) as f32;
            self.disc(
                window,
                (
                    centre.0 + at.radius * angle.cos(),
                    centre.1 + at.radius * angle.sin(),
                ),
                at.dot,
                color.opacity(at.alpha),
            );
        }
    }
}

#[derive(Clone, Copy)]
struct Ring {
    radius: f32,
    dot: f32,
    alpha: f32,
    from_angle: f32,
    to_angle: f32,
}

pub fn paint_copied_dots(window: &mut Window, canvas: &Canvas, age_ms: f32, ink: Hsla) {
    let frame = copied_frame(age_ms);
    let top = -std::f32::consts::FRAC_PI_2;
    canvas.ring(
        window,
        (0.0, 0.0),
        COPIED_DOTS,
        Ring {
            radius: 0.62 + 0.22 * frame.dots_out,
            dot: 0.045,
            alpha: frame.dots_alpha,
            from_angle: top,
            to_angle: top + std::f32::consts::TAU * (COPIED_DOTS - 1) as f32 / COPIED_DOTS as f32,
        },
        ink,
    );
}

pub fn paint_new_tab_sparkles(
    window: &mut Window,
    canvas: &Canvas,
    age_ms: f32,
    ink: Hsla,
    centre: (f32, f32),
) {
    let frame = new_tab_frame(age_ms);
    canvas.ring(
        window,
        centre,
        NEW_TAB_SPARKLES,
        Ring {
            radius: 0.12 + 0.3 * frame.sparkles_out,
            dot: 0.045,
            alpha: frame.sparkles_alpha,
            from_angle: -std::f32::consts::PI * 1.1,
            to_angle: std::f32::consts::PI * 0.35,
        },
        ink,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_toast_drops_into_place_without_passing_it() {
        assert_eq!(arrive(0.0).opacity, 0.0);
        assert_eq!(arrive(0.0).dy, -ARRIVE_DROP);
        assert_eq!(arrive(ARRIVE_FADE_MS).opacity, 1.0);
        assert!(
            arrive(ARRIVE_FADE_MS).dy > -4.0,
            "near its slot by 100 ms, as Dia"
        );
        assert_eq!(arrive(ARRIVE_MS), Pose::REST);
        let mut previous = -ARRIVE_DROP;
        for ms in (0..=300).step_by(5) {
            let dy = arrive(ms as f32).dy;
            assert!(dy <= 0.0, "never past its slot at {ms} ms");
            assert!(dy >= previous, "never moves back up at {ms} ms");
            previous = dy;
        }
    }

    #[test]
    fn a_toast_rises_and_fades_out_in_a_hundred_milliseconds() {
        assert_eq!(leave(0.0), Pose::REST);
        let half = leave(50.0);
        assert!(half.opacity > 0.4 && half.opacity < 0.6);
        assert!(half.dy > -LEAVE_RISE / 2.0, "it speeds up as it goes");
        assert_eq!(
            leave(LEAVE_MS as f32),
            Pose {
                opacity: 0.0,
                dy: -LEAVE_RISE
            }
        );
    }

    #[test]
    fn the_copied_check_follows_dias_timing_and_hands_off_to_the_glyph() {
        assert_eq!(copied_frame(COPIED_CIRCLE_AT).circle, 0.0);
        assert_eq!(
            copied_frame(COPIED_CIRCLE_AT + COPIED_CIRCLE_MS).circle,
            1.0
        );
        assert_eq!(copied_frame(COPIED_CHECK_AT).check, 0.0);
        assert!(copied_frame(COPIED_DOTS_AT + 60.0).dots_alpha > 0.0);
        assert_eq!(
            copied_frame(COPIED_DOTS_AT + COPIED_DOTS_MS).dots_alpha,
            0.0
        );
        assert_eq!(copied_frame(COPIED_CHECK_AT + COPIED_CHECK_MS).check, 1.0);
        assert!(COPIED_CHECK_AT + COPIED_CHECK_MS <= COPIED_SETTLED);
        assert!(COPIED_DOTS_AT + COPIED_DOTS_MS <= COPIED_SETTLED);
        assert!(!IconMotion::Copied.running(COPIED_SETTLED));
        let mut previous = 0.0;
        for ms in (0..=700).step_by(5) {
            let circle = copied_frame(ms as f32).circle;
            assert!(
                circle <= 1.0 && circle >= previous,
                "no overshoot at {ms} ms"
            );
            previous = circle;
        }
    }

    #[test]
    fn the_new_tab_square_draws_on_then_its_plus_and_sparkles_arrive() {
        assert_eq!(new_tab_frame(NEW_TAB_OUTLINE_AT).outline, 0.0);
        assert_eq!(
            new_tab_frame(NEW_TAB_OUTLINE_AT + NEW_TAB_OUTLINE_MS).outline,
            1.0
        );
        assert_eq!(new_tab_frame(NEW_TAB_BADGE_AT - 1.0).badge, 0.0);
        assert_eq!(
            new_tab_frame(NEW_TAB_BADGE_AT + NEW_TAB_BADGE_MS).badge,
            1.0
        );
        assert!(new_tab_frame(NEW_TAB_BADGE_AT + NEW_TAB_BADGE_MS + 60.0).sparkles_alpha > 0.0);
        assert_eq!(new_tab_frame(NEW_TAB_SETTLED).sparkles_alpha, 0.0);
        assert!(!IconMotion::NewTab.running(NEW_TAB_SETTLED));
    }

    #[test]
    fn a_partial_stroke_stops_part_way_along_its_line() {
        let line = [(0.0, 0.0), (3.0, 0.0), (3.0, 4.0)];
        assert_eq!(partial(&line, 0.0), vec![(0.0, 0.0)]);
        assert_eq!(partial(&line, 1.0), line.to_vec());
        assert_eq!(
            partial(&line, 0.5),
            vec![(0.0, 0.0), (3.0, 0.0), (3.0, 0.5)]
        );
    }

    fn area(regions: &[Region]) -> f32 {
        regions.iter().map(|region| region.w * region.h).sum()
    }

    fn overlap(a: &Region, b: &Region) -> f32 {
        let w = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
        let h = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
        w.max(0.0) * h.max(0.0)
    }

    #[test]
    fn the_new_tab_regions_tile_the_icon_box_once_the_outline_is_drawn() {
        for (point, size) in [(15.0, 20.0), (15.0 * 1.25, 25.0)] {
            let regions = NewTabRegions::new(point, size);
            let mut all = regions.outline(1.0);
            all.push(regions.inside());
            all.extend(regions.behind());
            assert!(
                (area(&all) - size * size).abs() < 1e-3,
                "the parts cover the box: {}",
                area(&all)
            );
            for (index, a) in all.iter().enumerate() {
                assert!(a.x >= 0.0 && a.y >= 0.0);
                assert!(a.x + a.w <= size + 1e-4 && a.y + a.h <= size + 1e-4);
                for b in &all[index + 1..] {
                    assert!(overlap(a, b) < 1e-4, "{a:?} overlaps {b:?}");
                }
            }
        }
    }

    #[test]
    fn snapped_regions_land_on_whole_scaled_points_and_still_tile_the_box() {
        for unit in [1.0, 1.25, 1.5] {
            let regions = NewTabRegions::new(15.0, 20.0);
            let mut all: Vec<Region> = regions.outline(1.0);
            all.push(regions.inside());
            all.extend(regions.behind());
            let all: Vec<Region> = all.into_iter().map(|region| region.snapped(unit)).collect();
            for region in &all {
                for edge in [region.x, region.y, region.w, region.h] {
                    let scaled = edge * unit;
                    assert!(
                        (scaled - scaled.round()).abs() < 1e-3,
                        "{region:?} at {unit}"
                    );
                }
            }
            assert!((area(&all) - 400.0).abs() < 1e-2, "{unit}: {}", area(&all));
            for (index, a) in all.iter().enumerate() {
                for b in &all[index + 1..] {
                    assert!(overlap(a, b) < 1e-4, "{a:?} overlaps {b:?} at {unit}");
                }
            }
        }
    }

    #[test]
    fn the_new_tab_outline_grows_from_the_bottom_centre_to_the_top_right() {
        let regions = NewTabRegions::new(15.0, 20.0);
        assert!(regions.outline(0.0).is_empty());
        let mut previous = 0.0;
        for step in 1..=20 {
            let now = area(&regions.outline(step as f32 / 20.0));
            assert!(now > previous, "it only grows, at step {step}");
            previous = now;
        }
        let start = regions.outline(0.05);
        let bottom = start.iter().map(|region| region.y).fold(f32::MAX, f32::min);
        assert!(bottom > 15.0, "it starts on the bottom edge: {start:?}");
        let inside = regions.inside();
        let (x0, y0) = ((20.0 - 19.3) / 2.0, (20.0 - 18.0) / 2.0);
        assert!(
            inside.x < x0 + 8.0
                && inside.x + inside.w > x0 + 14.8
                && inside.y < y0 + 7.3
                && inside.y + inside.h > y0 + 14.1,
            "the plus, measured from the 150 pt raster, sits inside: {inside:?}"
        );
    }

    #[test]
    fn the_copied_sweep_crosses_the_check_hole_left_to_right() {
        let at = |check: f32| copied_sweep(15.0, 20.0, check);
        assert!(
            at(0.0) <= 10.0 - 0.233 * 15.0,
            "nothing of the hole shows yet"
        );
        assert!(at(1.0) >= 10.0 + 0.247 * 15.0, "all of the hole shows");
        let mut previous = at(0.0);
        for step in 1..=20 {
            let now = at(step as f32 / 20.0);
            assert!(now >= previous);
            previous = now;
        }
    }
}
