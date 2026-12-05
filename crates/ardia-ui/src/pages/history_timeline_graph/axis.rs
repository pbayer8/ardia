use std::rc::Rc;

use super::{MINUTE, OVERVIEW_BINS, clock, formatted_clock};
use crate::pages::history_model::{day_start, next_day_start};

use crate::pages::history_timeline_model::MAX_WINDOW;
const MIN_WINDOW: i64 = MINUTE / 2;
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Folding {
    threshold: i64,
}

impl Folding {
    pub fn for_span(span: f64) -> Self {
        let threshold = [5_000, 15_000, 30_000, MINUTE, 2 * MINUTE, 5 * MINUTE]
            .into_iter()
            .find(|&threshold| threshold as f64 >= span / 24.)
            .unwrap_or(5 * MINUTE);
        Self { threshold }
    }

    fn shoulder(self) -> i64 {
        self.threshold / 10
    }

    fn width(self) -> f64 {
        self.threshold as f64 / 12.
    }
}

#[derive(Clone, Copy)]
pub(super) struct Gap {
    pub start: i64,
    pub end: i64,
    before: f64,
    width: f64,
}

impl Gap {
    fn between(a: i64, b: i64, before: f64, folding: Folding) -> Option<Self> {
        (b.saturating_sub(a) >= folding.threshold).then(|| Self {
            start: a + folding.shoulder(),
            end: b - folding.shoulder(),
            before,
            width: folding.width(),
        })
    }

    fn units(self, at: i64) -> f64 {
        if at < self.start {
            self.before - (self.start - at) as f64
        } else if at > self.end {
            self.before + self.width + (at - self.end) as f64
        } else {
            self.before + (at - self.start) as f64 * self.width / (self.end - self.start) as f64
        }
    }

    fn instant(self, units: f64) -> i64 {
        if units < self.before {
            self.start
                .saturating_add((units - self.before).round() as i64)
        } else if units > self.before + self.width {
            self.end
                .saturating_add((units - self.before - self.width).round() as i64)
        } else {
            self.start
                + ((units - self.before) / self.width * (self.end - self.start) as f64).round()
                    as i64
        }
    }
}

pub(super) struct Activity {
    pub points: Rc<Vec<i64>>,
    gaps: Vec<Gap>,
    pub folding: Folding,
}

impl Activity {
    pub fn new(points: Rc<Vec<i64>>, folding: Folding) -> Self {
        let mut gaps = Vec::<Gap>::new();
        for pair in points.windows(2) {
            if pair[1].saturating_sub(pair[0]) < folding.threshold {
                continue;
            }
            let at = pair[0] + folding.shoulder();
            let before = gaps.last().map_or(at as f64, |last| last.units(at));
            if let Some(gap) = Gap::between(pair[0], pair[1], before, folding) {
                gaps.push(gap);
            }
        }
        Self {
            points,
            gaps,
            folding,
        }
    }
}

#[derive(Clone)]
pub(super) struct Axis {
    pub activity: Rc<Activity>,
    pub first: i64,
    pub last: i64,
    first_units: f64,
    last_units: f64,
    head: Option<Gap>,
    tail: Option<Gap>,
}

impl Axis {
    pub fn new(activity: Rc<Activity>, first: i64, last: i64) -> Self {
        let folding = activity.folding;
        let head = activity.points.first().and_then(|&at| {
            Gap::between(
                first,
                at,
                (at - folding.shoulder()) as f64 - folding.width(),
                folding,
            )
        });
        let tail = activity.points.last().and_then(|&at| {
            let start = at.saturating_add(folding.shoulder());
            let before = activity
                .gaps
                .last()
                .map_or(start as f64, |g| g.units(start));
            Gap::between(at, last, before, folding)
        });
        let mut axis = Self {
            activity,
            first,
            last,
            first_units: 0.,
            last_units: 0.,
            head,
            tail,
        };
        axis.first_units = axis.recorded_units(first);
        axis.last_units = axis.recorded_units(last);
        axis
    }

    pub fn for_span(self: &Rc<Self>, span: f64) -> Rc<Self> {
        let folding = Folding::for_span(span);
        if self.activity.folding == folding {
            return self.clone();
        }
        let activity = Rc::new(Activity::new(self.activity.points.clone(), folding));
        Rc::new(Self::new(activity, self.first, self.last))
    }

    pub fn units(&self, at: i64) -> f64 {
        if at < self.first {
            return self.first_units - self.first.saturating_sub(at) as f64;
        }
        if at > self.last {
            return self.last_units + at.saturating_sub(self.last) as f64;
        }
        self.recorded_units(at)
    }

    fn recorded_units(&self, at: i64) -> f64 {
        if let Some(gap) = self.head.filter(|g| at < g.end) {
            return gap.units(at);
        }
        if let Some(gap) = self.tail.filter(|g| at >= g.start) {
            return gap.units(at);
        }
        let gaps = &self.activity.gaps;
        let n = gaps.partition_point(|g| g.start <= at);
        n.checked_sub(1).map_or(at as f64, |i| gaps[i].units(at))
    }

    pub fn instant(&self, units: f64) -> i64 {
        if units < self.first_units {
            return self
                .first
                .saturating_add((units - self.first_units).round() as i64);
        }
        if units > self.last_units {
            return self
                .last
                .saturating_add((units - self.last_units).round() as i64);
        }
        if let Some(gap) = self.head.filter(|g| units < g.before + g.width) {
            return gap.instant(units);
        }
        if let Some(gap) = self.tail.filter(|g| units >= g.before) {
            return gap.instant(units);
        }
        let gaps = &self.activity.gaps;
        let n = gaps.partition_point(|g| g.before <= units);
        n.checked_sub(1)
            .map_or(units.round() as i64, |i| gaps[i].instant(units))
    }

    pub fn gaps(&self, start: i64, end: i64) -> impl Iterator<Item = Gap> + '_ {
        let start = start.max(self.first);
        let end = end.min(self.last);
        let gaps = &self.activity.gaps;
        let a = gaps.partition_point(|g| g.end <= start);
        let b = gaps.partition_point(|g| g.start < end);
        self.head
            .into_iter()
            .chain(gaps[a..b.max(a)].iter().copied())
            .chain(self.tail)
            .filter(move |g| start < end && g.end > start && g.start < end)
            .map(|g| Gap {
                start: g.start.max(self.first),
                end: g.end.min(self.last),
                ..g
            })
    }

    pub fn centered(&self, center: i64, units: f64) -> (i64, i64) {
        let center = center.clamp(self.first, self.last);
        let anchor = self.units(center);
        let half = units.max(0.).min(MAX_WINDOW as f64) * 0.5;
        let start = self.instant(anchor - half);
        let end = self.instant(anchor + half);
        let span = end.saturating_sub(start);
        if (MIN_WINDOW..=MAX_WINDOW).contains(&span) {
            (start, end)
        } else {
            self.centered_window(center, span)
        }
    }

    pub fn centered_range(&self, start: i64, end: i64) -> (i64, i64) {
        let (start, end) = (start.min(end), start.max(end));
        let first = self.units(start);
        let width = self.units(end) - first;
        let middle = first + width * 0.5;
        let span = end.saturating_sub(start);
        if (self.first_units..=self.last_units).contains(&middle)
            && (MIN_WINDOW..=MAX_WINDOW).contains(&span)
        {
            return (start, end);
        }
        let center = self.instant(middle.clamp(self.first_units, self.last_units));
        if (MIN_WINDOW..=MAX_WINDOW).contains(&span) {
            self.centered(center, width)
        } else {
            self.centered_window(center, span)
        }
    }

    pub fn centered_window(&self, center: i64, span: i64) -> (i64, i64) {
        let center = center.clamp(self.first, self.last);
        let span = span.clamp(MIN_WINDOW, MAX_WINDOW);
        let latest = center.min(i64::MAX - span);
        let earliest = center.saturating_sub(span).min(latest);
        let anchor = self.units(center);
        let error = |start| (self.units(start) - anchor) + (self.units(start + span) - anchor);
        let symmetric = center.saturating_sub(span / 2).clamp(earliest, latest);
        let delta = error(symmetric);
        if delta == 0. {
            return (symmetric, symmetric + span);
        }
        let (mut lo, mut hi) = if delta < 0. {
            (symmetric, latest)
        } else {
            (earliest, symmetric)
        };
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if error(mid) < 0. {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let start = if lo > earliest && error(lo - 1).abs() < error(lo).abs() {
            lo - 1
        } else {
            lo
        };
        (start, start + span)
    }

    pub fn density(&self) -> [usize; OVERVIEW_BINS] {
        let points = &self.activity.points;
        let duration = (self.last - self.first) as f64;
        let mut last = points.partition_point(|&t| t < self.first);
        std::array::from_fn(|i| {
            let end = self.first + (duration * (i + 1) as f64 / OVERVIEW_BINS as f64) as i64;
            let stop = if i + 1 == OVERVIEW_BINS {
                points.partition_point(|&t| t <= self.last)
            } else {
                points.partition_point(|&t| t < end)
            };
            let value = stop.saturating_sub(last);
            last = stop;
            value
        })
    }
}

#[derive(Clone)]
pub(super) struct Chart {
    pub axis: Rc<Axis>,
    pub start: i64,
    pub end: i64,
    pub observed: i64,
    pub viewport: f32,
    origin: f64,
    pub units: f64,
}

impl Chart {
    pub fn new(axis: Rc<Axis>, range: (i64, i64), viewport: f32) -> Self {
        let (start, end) = range;
        let origin = axis.units(start);
        let units = (axis.units(end) - origin).max(f64::EPSILON);
        let viewport = viewport.max(1.);
        let observed = end.clamp(axis.first, axis.last);
        Self {
            axis,
            start,
            end,
            observed,
            viewport,
            origin,
            units,
        }
    }

    pub fn x(&self, at: i64) -> f32 {
        let fraction = (self.axis.units(at) - self.origin) / self.units;
        (fraction.clamp(-2., 3.) * f64::from(self.viewport)) as f32
    }

    pub fn at(&self, x: f32) -> i64 {
        self.axis
            .instant(self.origin + f64::from(x / self.viewport) * self.units)
    }

    pub fn center(&self) -> i64 {
        self.axis
            .instant(self.origin + self.units * 0.5)
            .clamp(self.axis.first, self.axis.last)
    }

    pub fn zoom_at(&self, fraction: f64, factor: f64) -> (Rc<Axis>, (i64, i64)) {
        let span = self.end.abs_diff(self.start) as f64 * factor;
        let axis = self
            .axis
            .for_span(span.clamp(MIN_WINDOW as f64, MAX_WINDOW as f64));
        let current = Self::new(axis.clone(), (self.start, self.end), self.viewport);
        let requested = (current.units * factor).clamp(1., MAX_WINDOW as f64);
        let instant = self.axis.instant(self.origin + self.units * fraction);
        let anchor = axis.units(instant);
        let range = |width: f64| {
            let center =
                (anchor + (0.5 - fraction) * width).clamp(axis.first_units, axis.last_units);
            (
                axis.instant(center - width * 0.5),
                axis.instant(center + width * 0.5),
            )
        };
        let (start, end) = range(requested);
        let span = end - start;
        if (MIN_WINDOW..=MAX_WINDOW).contains(&span) {
            return (axis, (start, end));
        }
        let (mut low, mut high, limit) = if span < MIN_WINDOW {
            (requested, current.units.max(requested), MIN_WINDOW)
        } else {
            (current.units.min(requested), requested, MAX_WINDOW)
        };
        let mut valid = (self.start, self.end);
        for _ in 0..32 {
            let middle = (low + high) * 0.5;
            let (start, end) = range(middle);
            let span = end - start;
            if (MIN_WINDOW..=MAX_WINDOW).contains(&span) {
                valid = (start, end);
            }
            if span < limit {
                low = middle;
            } else {
                high = middle;
            }
        }
        (axis, valid)
    }

    pub fn local_days(&self) -> impl Iterator<Item = (i64, i64)> {
        let start = self.start.max(self.axis.first);
        let end = self.end.min(self.axis.last);
        std::iter::successors((start <= end).then(|| day_start(start)), move |&date| {
            let next = next_day_start(date);
            (next > date && next <= end).then_some(next)
        })
        .map(|date| (date, next_day_start(date)))
    }

    pub fn major_tick(&self) -> i64 {
        tick_step(self.units / f64::from(self.viewport))
    }

    pub fn tick_label(&self, at: i64) -> String {
        let expanded = self
            .axis
            .gaps(at, at.saturating_add(1))
            .next()
            .map_or(1., |gap| {
                (gap.end - gap.start) as f64
                    / (self.axis.units(gap.end) - self.axis.units(gap.start)).max(f64::EPSILON)
            });
        match tick_step(expanded * self.units / f64::from(self.viewport)) {
            0..1000 => formatted_clock(at, "%H:%M:%S%.3f"),
            1000..MINUTE => formatted_clock(at, "%H:%M:%S"),
            _ => clock(at),
        }
    }

    pub fn ticks(&self) -> Vec<(i64, bool)> {
        let mut slices = Vec::new();
        let mut start = self.start.max(self.axis.first);
        let end = self.end.min(self.axis.last);
        for gap in self.axis.gaps(start, end) {
            let a = gap.start.max(start);
            let b = gap.end.min(end);
            if a > start {
                slices.push((start, a));
            }
            if self.x(b) - self.x(a) >= 100. {
                slices.push((a, b));
            }
            start = b;
        }
        if start < end {
            slices.push((start, end));
        }
        let mut ticks = Vec::new();
        let mut last_label = -60.;
        for (a, b) in slices {
            let scale = (b - a) as f64 / f64::from((self.x(b) - self.x(a)).max(1.));
            let step = tick_step(scale);
            let minor = (step / if step == 15 * MINUTE { 3 } else { 4 }).max(1);
            for (day, next) in self.local_days() {
                let begin = a.max(day);
                let end = b.min(next);
                if begin >= end {
                    continue;
                }
                let delta = (begin - day).rem_euclid(minor);
                let first = if delta == 0 {
                    begin
                } else {
                    begin + minor - delta
                };
                for t in (first..end).step_by(minor as usize) {
                    let x = self.x(t);
                    let major = (t - day).rem_euclid(step) == 0 && x - last_label >= 53.;
                    if major {
                        last_label = x;
                    }
                    ticks.push((t, major));
                }
            }
        }
        ticks
    }
}

fn tick_step(ms_per_pixel: f64) -> i64 {
    [
        1,
        2,
        5,
        10,
        20,
        50,
        100,
        200,
        500,
        1_000,
        2_000,
        5_000,
        10_000,
        15_000,
        30_000,
        MINUTE,
        2 * MINUTE,
        5 * MINUTE,
        10 * MINUTE,
        15 * MINUTE,
        30 * MINUTE,
        60 * MINUTE,
        120 * MINUTE,
        180 * MINUTE,
        240 * MINUTE,
        360 * MINUTE,
        720 * MINUTE,
        1440 * MINUTE,
        2880 * MINUTE,
    ]
    .into_iter()
    .find(|&ms| ms as f64 / ms_per_pixel >= 58.)
    .unwrap_or(2880 * MINUTE)
}
