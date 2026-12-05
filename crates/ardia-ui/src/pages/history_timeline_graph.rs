mod axis;
mod interaction;
mod projection;
mod ruler;
#[cfg(test)]
mod tests;

pub(super) use projection::FolderKey;
use projection::LaneLayout;

use axis::{Activity, Axis, Chart};
use interaction::{CanvasGrab, PanAxis};

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::time::{Duration, Instant};

use ardia_state::groups::GroupColor;
use chrono::{Local, TimeZone};
use gpui::{
    AnyElement, App, Context, Entity, FontWeight, Hsla, IntoElement, MouseButton, ParentElement,
    Pixels, Render, ScrollHandle, SharedString, Styled, Window, canvas, div, point, prelude::*,
};

use super::history_model::host_label;
use super::history_timeline::INFERRED_LAYOUT_LABEL;
use super::history_timeline_model::{DAY_MS, Lane, TimelineSlice, Visit};
use crate::look::Palette;
use crate::primitives::a11y::{Accessible, Role};
use crate::primitives::controls::hover_card_surface;
use crate::primitives::favicon::{Favicon, render_favicon};
use crate::scale::{points, px};
use crate::sidebar::group_list::{CHEVRON_BOX, disclosure};

const MINUTE: i64 = 60_000;
const ROW: f32 = 42.0;
const BAND: f32 = 30.0;
const BAR_RADIUS: f32 = 7.;
const SECTION_INSET: f32 = 6.;
const SECTION_HEIGHT: f32 = 26.;
const FOLDER_TITLE: f32 = 19.;
const FOLDER_PAD: f32 = 3.;
const FOLDER_ICON_SLOT: f32 = 18.;
const HEADING_GAP: f32 = 6.;
const STICKY_FOLDER_INDENT: f32 = 12.;
const OVERVIEW_BINS: usize = 72;
const TOP: f32 = 10.0;
const TITLE_SIZE: f32 = 12.0;

type Seek = Rc<dyn Fn(i64, &mut App)>;
type Inspect = Rc<dyn Fn(String, &mut App)>;
type OpenVisit = Rc<dyn Fn(&str, &str, &mut App)>;
type ResolveIcon<'a> = &'a dyn Fn(&Visit) -> Favicon;
type FolderIcon<'a> = &'a dyn Fn(usize, Option<GroupColor>, bool) -> AnyElement;
type IconColors = Rc<RefCell<HashMap<u64, Option<Hsla>>>>;

enum FocusTarget {
    Lane(String),
    Folder(FolderKey),
}

struct ScrollFocus {
    target: FocusTarget,
    at: i64,
    started: Option<Instant>,
    from_y: f32,
    progress: f32,
}

#[derive(PartialEq)]
struct HoverViewport {
    start: i64,
    end: i64,
    top: f32,
    bounds: gpui::Bounds<Pixels>,
}

pub struct GraphState {
    scroll: ScrollHandle,
    width: Option<f32>,
    axis: Option<Rc<Axis>>,
    range: Option<(i64, i64)>,
    grab: Option<CanvasGrab>,
    focus: Option<ScrollFocus>,
    selected_folder: Option<(FolderKey, i64)>,
    overview_grab: Option<i64>,
    pan_axis: PanAxis,
    layout: Option<Rc<LaneLayout>>,
    hover_viewport: Option<HoverViewport>,
    folds: projection::Folds,
    icon_colors: IconColors,
}

impl GraphState {
    pub(super) fn folder_open(&self, key: &FolderKey) -> bool {
        self.folds.folder_open(key)
    }

    pub(super) fn toggle_snapshot_folder(&mut self, key: &FolderKey, day: &TimelineSlice, at: i64) {
        if self.folds.folder_open(key) {
            self.stop_focus();
            self.folds
                .toggle(&projection::FoldTarget::Folder(key.clone()));
            if self
                .selected_folder
                .as_ref()
                .is_some_and(|(folder, _)| folder == key)
            {
                self.selected_folder = None;
            }
            self.layout = None;
        } else {
            self.focus_snapshot_folder(key, day, at);
        }
    }

    pub(super) fn focus_snapshot_folder(&mut self, key: &FolderKey, day: &TimelineSlice, at: i64) {
        self.stop_focus();
        self.folds.reveal_folder(day, key, at);
        self.selected_folder = Some((key.clone(), at));
        self.focus_on(FocusTarget::Folder(key.clone()), at);
        self.layout = None;
    }

    pub(super) fn clear_folder_selection(&mut self) -> bool {
        self.selected_folder.take().is_some()
    }

    pub fn new() -> Self {
        Self {
            scroll: ScrollHandle::new(),
            width: None,
            axis: None,
            range: None,
            grab: None,
            focus: None,
            selected_folder: None,
            overview_grab: None,
            pan_axis: Default::default(),
            layout: None,
            hover_viewport: None,
            folds: Default::default(),
            icon_colors: Default::default(),
        }
    }

    pub fn set_history(&mut self, first: i64, last: i64, points: Rc<Vec<i64>>) {
        let first = first.min(last.saturating_sub(1));
        if self.axis.as_ref().is_some_and(|axis| {
            axis.first == first && axis.last == last && Rc::ptr_eq(&axis.activity.points, &points)
        }) {
            return;
        }
        let activity = self
            .axis
            .as_ref()
            .filter(|axis| Rc::ptr_eq(&axis.activity.points, &points))
            .map_or_else(
                || Rc::new(Activity::new(points)),
                |axis| axis.activity.clone(),
            );
        let axis = Rc::new(Axis::new(activity, first, last));
        self.range = Some(match self.chart() {
            Some(old) if old.center() >= old.axis.last.saturating_sub(1) => {
                axis.centered(last, old.units)
            }
            Some(old) if old.end == old.axis.last => {
                axis.centered_range(last - (old.end - old.start), last)
            }
            Some(old) => axis.centered_range(old.start, old.end),
            None => axis.centered_window(last, DAY_MS),
        });
        self.axis = Some(axis);
    }

    pub fn viewport(&self) -> Option<(i64, i64)> {
        self.range
    }

    pub fn playhead(&self) -> Option<i64> {
        self.chart().map(|chart| chart.center())
    }

    pub fn set_range(&mut self, start: i64, end: i64) {
        self.stop_focus();
        if let Some(axis) = &self.axis {
            self.range = Some(axis.centered_range(start, end));
        }
    }

    pub fn set_centered_window(&mut self, at: i64, span: i64) {
        self.stop_focus();
        if let Some(axis) = &self.axis {
            self.range = Some(axis.centered_window(at, span));
        }
    }

    fn chart(&self) -> Option<Chart> {
        Some(Chart::new(
            self.axis.clone()?,
            self.range?,
            self.width.unwrap_or(520.),
        ))
    }

    pub fn reveal_time(&mut self, at: i64) {
        self.stop_focus();
        if let Some(chart) = self.chart() {
            self.range = Some(chart.axis.centered(at, chart.units));
        }
    }

    pub fn zoom(&mut self, direction: i32) {
        if let Some(chart) = self.chart() {
            self.scale_centered(&chart, if direction < 0 { 1.5 } else { 1. / 1.5 });
        }
    }

    fn scale_centered(&mut self, chart: &Chart, factor: f64) {
        self.stop_focus();
        self.range = Some(chart.axis.centered(chart.center(), chart.units * factor));
    }

    fn pan_from(&mut self, center: i64, units: f64, fraction: f64) {
        self.stop_focus();
        if let Some(axis) = &self.axis {
            let time = axis.instant(axis.units(center) + units * fraction);
            self.range = Some(axis.centered(time, units));
        }
    }

    pub fn focus_snapshot(&mut self, day: &TimelineSlice, lane: String, at: i64) {
        if let Some(index) = day.lanes.iter().position(|l| l.id == lane)
            && self.folds.reveal(day, index, at)
        {
            self.layout = None;
        }
        self.focus_on(FocusTarget::Lane(lane), at);
    }

    fn focus_on(&mut self, target: FocusTarget, at: i64) {
        self.focus = Some(ScrollFocus {
            target,
            at,
            started: None,
            from_y: -points(self.scroll.offset().y),
            progress: 0.,
        });
    }

    pub fn stop_focus(&mut self) {
        self.focus = None;
    }

    pub fn advance_focus(&mut self, window: &Window, reduce_motion: bool) {
        let Some(focus) = &mut self.focus else { return };
        let now = Instant::now();
        if let Some(start) = focus.started {
            let t = if reduce_motion {
                1.
            } else {
                (now.duration_since(start).as_secs_f64() / 0.24).min(1.)
            };
            focus.progress = ardia_theme::motion::ease_out_cubic(t) as f32;
        } else {
            focus.started = Some(now);
        }
        if focus.progress < 1. {
            window.request_animation_frame();
        }
    }

    fn position_focus(&mut self, layout: &LaneLayout) {
        let Some(focus) = &self.focus else { return };
        let height = points(self.scroll.bounds().size.height);
        let center = match &focus.target {
            FocusTarget::Lane(lane) => layout
                .day
                .lanes
                .iter()
                .position(|l| &l.id == lane)
                .and_then(|i| layout.row_at(i, focus.at))
                .map(|row| layout.row_y(row) + BAND / 2.),
            FocusTarget::Folder(key) => layout.folder_at(key, focus.at).map(|folder| {
                let top = layout.row_y(folder.row);
                if folder.bottom - top > height {
                    top + FOLDER_TITLE / 2.
                } else {
                    (top + folder.bottom) / 2.
                }
            }),
        };
        if let Some(center) = center
            && height > BAND
        {
            let max = (layout.row_y(layout.rows.len()) + TOP - height).max(0.);
            let target = (center - height * 0.5).clamp(0., max);
            let top = focus.from_y + (target - focus.from_y) * focus.progress;
            self.scroll
                .set_offset(point(self.scroll.offset().x, px(-top)));
        }
        if focus.progress >= 1. {
            self.focus = None;
        }
    }
}

fn clock(at: i64) -> String {
    formatted_clock(at, "%H:%M")
}

fn formatted_clock(at: i64, format: &str) -> String {
    Local
        .timestamp_millis_opt(at)
        .single()
        .map_or_else(String::new, |time| time.format(format).to_string())
}

fn time_span(start: i64, end: i64) -> String {
    let elapsed = end.saturating_sub(start);
    if elapsed <= 0 {
        return clock(start);
    }
    let start_date = Local
        .timestamp_millis_opt(start)
        .single()
        .map(|t| t.date_naive());
    let end_date = Local
        .timestamp_millis_opt(end)
        .single()
        .map(|t| t.date_naive());
    let style = if start_date != end_date {
        "%b %-d, %H:%M"
    } else if elapsed < MINUTE {
        "%H:%M:%S"
    } else {
        "%H:%M"
    };
    let length = if elapsed < 1000 {
        "<1s".into()
    } else {
        elapsed_label(elapsed)
    };
    format!(
        "{} – {} · {length}",
        formatted_clock(start, style),
        formatted_clock(end, style)
    )
}

fn label(visit: &Visit) -> SharedString {
    let title = if visit.title.is_empty() {
        host_label(&visit.url)
    } else {
        visit.title.clone()
    };
    ardia_state::tabs::single_line(&title).into()
}

#[derive(Clone)]
struct ExpandedTitle {
    lane: String,
    at: i64,
    title: SharedString,
    url: SharedString,
    timing: SharedString,
    icon: Favicon,
    seek: Seek,
    inspect: Inspect,
    open: OpenVisit,
    p: Palette,
}

impl Render for ExpandedTitle {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let lane = self.lane.clone();
        let link_lane = lane.clone();
        let url = self.url.clone();
        let at = self.at;
        let seek = self.seek.clone();
        let inspect = self.inspect.clone();
        let open = self.open.clone();
        hover_card_surface(&p)
            .id("history-timeline-hover-card")
            .a11y_button(self.title.clone())
            .focusable()
            .tab_index(0)
            .on_click(move |_, _, cx| {
                seek(at, cx);
                inspect(lane.clone(), cx);
                cx.stop_propagation();
            })
            .cursor_pointer()
            .max_w(px(430.0))
            .px(px(11.0))
            .py(px(9.0))
            .flex()
            .items_start()
            .gap(px(8.0))
            .child(
                div()
                    .flex_none()
                    .mt(px(2.0))
                    .child(render_favicon(&self.icon, 16.0, &p)),
            )
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .text_color(p.text)
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(13.0))
                            .child(self.title.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap(px(8.))
                            .when(!url.is_empty(), |s| {
                                s.child(
                                    div()
                                        .id("history-timeline-hover-url")
                                        .a11y(Role::Link, url.clone())
                                        .focusable()
                                        .tab_index(0)
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(11.5))
                                        .text_color(p.accent)
                                        .cursor_pointer()
                                        .hover(|s| s.underline())
                                        .child(url.clone())
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            open(&link_lane, &url, cx);
                                        }),
                                )
                            })
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(11.0))
                                    .text_color(p.text_secondary)
                                    .child(self.timing.clone()),
                            ),
                    ),
            )
    }
}

fn vertical_line(x: f32, y: f32, height: f32, color: Hsla) -> gpui::Div {
    div()
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(1.0))
        .h(px(height))
        .bg(color)
}

fn favicon_accent(image: &gpui::Image) -> Option<Hsla> {
    let thumbnail = crate::primitives::web_image::thumbnail(&image.bytes, 20)?;
    let mut bins = [[0.0_f32; 4]; 18];
    let mut opaque = 0.0;
    for pixel in thumbnail.pixels() {
        let [r, g, b, a] = pixel.0.map(|value| f32::from(value) / 255.0);
        let chroma = r.max(g).max(b) - r.min(g).min(b);
        opaque += a;
        if a < 0.15 || chroma < 0.09 {
            continue;
        }
        let sample = Hsla::from(gpui::Rgba { r, g, b, a });
        let index = ((sample.h * bins.len() as f32).round() as usize) % bins.len();
        let weight = chroma * a;
        let bin = &mut bins[index];
        bin[0] += r * weight;
        bin[1] += g * weight;
        bin[2] += b * weight;
        bin[3] += weight;
    }
    if opaque == 0.0 {
        return None;
    }
    let [r, g, b, weight] = bins.into_iter().max_by(|a, b| a[3].total_cmp(&b[3]))?;
    if weight < opaque * 0.018 {
        return Some(gpui::hsla(0.0, 0.0, 0.5, 1.0));
    }
    Some(
        gpui::Rgba {
            r: r / weight,
            g: g / weight,
            b: b / weight,
            a: 1.0,
        }
        .into(),
    )
}

fn page_color(visit: &Visit, icon: &Favicon, cache: &IconColors, p: &Palette) -> Hsla {
    let image = match icon {
        Favicon::Image(image) | Favicon::Template { image, .. } => Some(image.clone()),
        Favicon::Site(site)
        | Favicon::Remote {
            site: Some(site), ..
        } => Some(site.image(false)),
        _ => None,
    };
    let sampled = image.and_then(|image| {
        if let Some(color) = cache.borrow().get(&image.id) {
            return *color;
        }
        let color = favicon_accent(&image);
        let mut cache = cache.borrow_mut();
        if cache.len() >= 1024 {
            cache.clear();
        }
        cache.insert(image.id, color);
        color
    });
    let mut color = sampled.unwrap_or_else(|| {
        let host = ardia_state::omnibox::url::host_of(&visit.url);
        if host.is_empty() {
            return p.text_secondary;
        }
        let mut hash = DefaultHasher::new();
        host.hash(&mut hash);
        gpui::hsla((hash.finish() % 360) as f32 / 360.0, 0.52, 0.5, 1.0)
    });
    color.l = if p.dark {
        color.l.clamp(0.58, 0.72)
    } else {
        color.l.clamp(0.36, 0.52)
    };
    color
}

fn page_fill(color: Hsla, asleep: bool, p: &Palette) -> Hsla {
    let mut alpha = if asleep {
        0.085
    } else if p.dark {
        0.34
    } else {
        0.29
    };
    let rgba = |color: Hsla| {
        let value = gpui::Rgba::from(color);
        ardia_theme::RgbaColor::new(value.r, value.g, value.b, value.a)
    };
    let ink = rgba(p.text);
    loop {
        let fill = p.card.blend(color.opacity(alpha));
        if ink.contrast_ratio(rgba(fill)) >= 4.5 || alpha < 0.04 {
            return fill;
        }
        alpha *= 0.6;
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Evidence {
    Page,
    Asleep,
    Inferred,
    Unmeasured,
    Unknown,
}

fn interval_at(ranges: &[(i64, i64)], at: i64) -> bool {
    containing_interval(ranges, at).is_some()
}

fn containing_interval(ranges: &[(i64, i64)], at: i64) -> Option<(i64, i64)> {
    ranges
        .get(ranges.partition_point(|&(_, end)| end <= at))
        .copied()
        .filter(|&(start, _)| start <= at)
}

fn evidence_at(lane: &Lane, visit: &Visit, at: i64) -> Evidence {
    if interval_at(&lane.unknown, at) {
        return Evidence::Unknown;
    }
    let recorded_end = visit
        .at
        .saturating_add(visit.duration_ms.unwrap_or_default());
    if let Some((start, _)) = containing_interval(&lane.inferred, at)
        && !(visit.inferred_tab && start <= visit.at && at < recorded_end)
    {
        return Evidence::Inferred;
    }
    if interval_at(&lane.sleeping, at) {
        return Evidence::Asleep;
    }
    if at >= recorded_end && (lane.reconstructed || !lane.attributed || visit.url.is_empty()) {
        return Evidence::Unmeasured;
    }
    Evidence::Page
}

fn evidence_boundaries(lane: &Lane, visit: &Visit, start: i64, end: i64) -> Vec<i64> {
    let mut times = vec![start, end];
    for ranges in [&lane.sleeping, &lane.inferred, &lane.unknown] {
        let first = ranges.partition_point(|&(_, stop)| stop <= start);
        for &(a, b) in ranges[first..].iter().take_while(|&&(a, _)| a < end) {
            times.extend([a.max(start), b.min(end)]);
        }
    }
    if (lane.reconstructed || !lane.attributed || visit.inferred_tab || visit.url.is_empty())
        && let Some(duration) = visit.duration_ms
    {
        times.push(visit.at.saturating_add(duration).clamp(start, end));
    }
    times.sort_unstable();
    times.dedup();
    times
}

fn observation_span(lane: &Lane, visit: &Visit, next: i64, at: i64) -> (i64, i64) {
    let recorded = visit.at.saturating_add(visit.duration_ms.unwrap_or(0));
    if visit.inferred_tab
        && let Some((_, until)) = containing_interval(&lane.inferred, visit.at)
        && at < until
    {
        return (visit.at, next.min(until).min(recorded));
    }
    let mut start = visit.at;
    let mut end = if lane.reconstructed || !lane.attributed {
        next.min(recorded)
    } else {
        next
    };
    for ranges in [&lane.unknown, &lane.inferred] {
        let i = ranges.partition_point(|&(_, b)| b <= at);
        if let Some(&(_, until)) = ranges[..i].last() {
            start = start.max(until);
        }
        if let Some(&(from, _)) = ranges.get(i) {
            end = end.min(from);
        }
    }
    (start, end.max(start))
}

struct BarBounds {
    left: f32,
    width: f32,
    cap_left: bool,
    cap_right: bool,
}

struct StickyFolderHeading {
    scroll_top: f32,
    fill: Hsla,
}

struct Drawing<'a> {
    chart: Chart,
    day: &'a TimelineSlice,
    layout: &'a LaneLayout,
    graph: Entity<GraphState>,
    on_open: OpenVisit,
    left: f32,
    first_row: usize,
    last_row: usize,
    allow_hover: bool,
    playhead: i64,
    selected: Option<&'a str>,
    selected_folder: Option<(FolderKey, i64)>,
    resolve_icon: ResolveIcon<'a>,
    folder_icon: FolderIcon<'a>,
    icon_colors: IconColors,
    on_seek: Seek,
    on_inspect: Inspect,
    p: Palette,
}

impl Drawing<'_> {
    fn toggle(
        &self,
        key: projection::FoldTarget,
        anchor: Option<f32>,
    ) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + use<> {
        let graph = self.graph.clone();
        move |_, win, cx| {
            graph.update(cx, |g, cx| {
                g.stop_focus();
                if let Some(y) = anchor {
                    g.scroll.set_offset(point(g.scroll.offset().x, px(-y)));
                }
                g.folds.toggle(&key);
                g.layout = None;
                cx.notify();
            });
            win.refresh();
            cx.stop_propagation();
        }
    }

    fn row_toggle(
        &self,
        row: usize,
        left: f32,
        top: f32,
        max_width: f32,
        h: &projection::Header,
        sticky_folder: Option<StickyFolderHeading>,
    ) -> AnyElement {
        use crate::primitives::icons::{Icon, icon};
        let p = self.p;
        let accessible = format!(
            "{} {}, {} tabs",
            if h.open { "Collapse" } else { "Expand" },
            h.title,
            h.count
        );
        let anchor = sticky_folder
            .as_ref()
            .map(|folder| folder.scroll_top)
            .or_else(|| {
                (!h.folder && top > self.layout.row_y(row))
                    .then(|| (self.layout.row_y(row) - SECTION_INSET).max(0.))
            });
        let badge_fill = sticky_folder
            .as_ref()
            .map(|folder| p.card.alpha(1.).blend(folder.fill))
            .or_else(|| (!h.folder).then(|| p.card.alpha(1.)));
        let hover_fill = badge_fill.map_or(p.row_hover, |fill| fill.blend(p.row_hover));
        let section_caret = if h.open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        };
        div()
            .id(("history-track-heading", row))
            .absolute()
            .left(px(left))
            .top(px(top))
            .max_w(px(max_width))
            .h(px(if h.folder {
                FOLDER_TITLE
            } else {
                SECTION_HEIGHT
            }))
            .flex()
            .items_center()
            .gap(px(HEADING_GAP))
            .px(px(if h.folder { 4. } else { 7. }))
            .rounded(px(6.))
            .when_some(badge_fill, |s, fill| s.bg(fill).block_mouse_except_scroll())
            .cursor_pointer()
            .hover(move |s| s.bg(hover_fill))
            .a11y_button(accessible)
            .aria_expanded(h.open)
            .focusable()
            .tab_index(0)
            .when(h.folder, |s| {
                s.child(
                    div()
                        .w(px(FOLDER_ICON_SLOT))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child((self.folder_icon)(row, h.color, h.open)),
                )
            })
            .when(!h.folder, |s| {
                s.child(icon(section_caret, 10., p.text_secondary))
            })
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(if h.folder { 12. } else { 12.5 }))
                    .font_weight(if h.folder {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::SEMIBOLD
                    })
                    .text_color(p.text)
                    .child(h.title.clone()),
            )
            .when(h.folder, |s| {
                s.child(disclosure(p.text_secondary, if h.open { 1. } else { 0. }))
            })
            .child(
                div()
                    .flex_none()
                    .text_size(px(11.))
                    .text_color(p.text_tertiary)
                    .child(h.count.to_string()),
            )
            .on_click(self.toggle(h.key.clone(), anchor))
            .into_any_element()
    }

    fn folders(
        &self,
        top: f32,
        height: f32,
        window: &Window,
    ) -> (Vec<AnyElement>, Vec<AnyElement>) {
        use crate::sidebar::group_list::{group_box, group_surface};
        let mut boxes = Vec::new();
        let mut titles = Vec::new();
        let mut pinned = Vec::new();
        let sections = &self.layout.sections;
        let next_section =
            sections.partition_point(|&row| self.layout.row_y(row) <= top + SECTION_INSET);
        let active = next_section.checked_sub(1).map(|i| sections[i]);
        let next = sections.get(next_section).copied();
        let below_section = active.map_or(top, |row| {
            self.section_y(row, next, top) + SECTION_HEIGHT + SECTION_INSET
        });
        let mut ancestors: Vec<(usize, f32)> = Vec::new();
        for folder in self.layout.enclosures.iter().rev() {
            if folder.row >= self.last_row
                || folder.last < self.first_row
                || folder.end < self.chart.start
                || folder.start > self.chart.observed
            {
                continue;
            }
            let heading = self.layout.rows[folder.row].heading.as_ref().unwrap();
            let left_edge = self.left;
            let right_edge = self.left + self.chart.viewport;
            let count = heading.count.to_string();
            let label_width = ruler::text_width(&heading.title, 12., FontWeight::MEDIUM, window);
            let count_width = ruler::text_width(&count, 11., FontWeight::NORMAL, window);
            let controls_width = FOLDER_ICON_SLOT + CHEVRON_BOX + 3. * HEADING_GAP + 8.;
            let min_width = (label_width + count_width + controls_width + 2. * folder.padding)
                .min((right_edge - left_edge) * 0.5);
            let start = self.chart.x(folder.start) - folder.padding;
            let end = self.chart.x(folder.end) + folder.padding + 4.;
            let left = start.clamp(left_edge, right_edge - min_width);
            let right = end.clamp(left + min_width, right_edge);
            let folder_top = self.layout.row_y(folder.row);
            let color = heading
                .color
                .filter(|&c| c != ardia_state::groups::GroupColor::NoColor);
            let (fill, stroke, _) = group_surface(color, (self.p.group_box, self.p.group_stroke));
            let selected = self.selected_folder.as_ref().is_some_and(|(key, at)| {
                matches!(&heading.key, projection::FoldTarget::Folder(id) if id == key)
                    && folder.start <= *at
                    && *at <= folder.end
            });
            boxes.push(
                div()
                    .absolute()
                    .left(px(left))
                    .top(px(folder_top))
                    .w(px(right - left))
                    .h(px(folder.bottom - folder_top))
                    .child(
                        group_box(fill, stroke, 1.)
                            .when(selected, |s| {
                                s.border(px(2.)).border_color(self.p.text_secondary)
                            })
                            .rounded_l(px(if start >= left_edge {
                                BAR_RADIUS + folder.padding
                            } else {
                                0.
                            }))
                            .rounded_r(px(if end <= right_edge {
                                BAR_RADIUS + folder.padding
                            } else {
                                0.
                            })),
                    )
                    .into_any_element(),
            );
            while ancestors.last().is_some_and(|&(last, _)| last < folder.row) {
                ancestors.pop();
            }
            let y = folder_top + FOLDER_PAD;
            let stick_y = ancestors.last().map_or(below_section, |&(_, y)| y);
            if heading.open
                && active.is_some_and(|row| row < folder.row)
                && next.is_none_or(|row| folder.row < row)
                && y < stick_y
                && stick_y + FOLDER_TITLE <= folder.bottom.min(top + height)
            {
                let inset = SECTION_INSET + (ancestors.len() + 1) as f32 * STICKY_FOLDER_INDENT;
                pinned.push(self.row_toggle(
                    folder.row,
                    left_edge + inset,
                    stick_y,
                    (self.chart.viewport - inset - SECTION_INSET).max(0.),
                    heading,
                    Some(StickyFolderHeading {
                        scroll_top: (top + y - stick_y).max(0.),
                        fill,
                    }),
                ));
                ancestors.push((folder.last, stick_y + FOLDER_TITLE + FOLDER_PAD));
            } else if folder.row >= self.first_row {
                titles.push(self.row_toggle(
                    folder.row,
                    left + FOLDER_PAD,
                    y,
                    (right - left - 2. * FOLDER_PAD).max(0.),
                    heading,
                    None,
                ));
            }
        }
        titles.extend(pinned.into_iter().rev());
        (boxes, titles)
    }

    fn track_band(&self, row: usize) -> (f32, f32) {
        if self.layout.rows[row]
            .heading
            .as_ref()
            .is_some_and(|h| h.folder && !h.open)
        {
            (self.layout.row_y(row) + FOLDER_TITLE + FOLDER_PAD, BAND)
        } else {
            (self.layout.row_y(row), BAND)
        }
    }

    fn hover_card(
        &self,
        mark: projection::Mark,
        icon: Favicon,
    ) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + use<> {
        let day = self.layout.day.clone();
        let chart = self.chart.clone();
        let graph = self.graph.clone();
        let seek = self.on_seek.clone();
        let inspect = self.on_inspect.clone();
        let open = self.on_open.clone();
        let p = self.p;
        move |window, cx| {
            let lane = &day.lanes[mark.lane];
            let x = window.mouse_position().x - graph.read(cx).scroll.bounds().left();
            let hovered = chart.at(points(x));
            let at = if (mark.start..mark.end).contains(&hovered) {
                hovered
            } else {
                mark.start
            };
            let i = lane.visits[mark.visit..].partition_point(|visit| visit.at <= at);
            let index = mark.visit + i.saturating_sub(1);
            let visit = &lane.visits[index];
            let (at, timing) = if evidence_at(lane, visit, at) == Evidence::Inferred {
                (at, INFERRED_LAYOUT_LABEL.into())
            } else {
                let next = lane
                    .visits
                    .get(index + 1)
                    .map(|v| v.at)
                    .or(lane.end)
                    .unwrap_or(day.observed_until);
                let (start, end) = observation_span(lane, visit, next, at);
                (start.max(mark.start), time_span(start, end).into())
            };
            cx.new(|_| ExpandedTitle {
                lane: lane.id.clone(),
                at: at.clamp(chart.start, chart.observed),
                title: label(visit),
                url: visit.url.clone().into(),
                timing,
                icon: icon.clone(),
                seek: seek.clone(),
                inspect: inspect.clone(),
                open: open.clone(),
                p,
            })
            .into()
        }
    }

    fn joined(&self, left: projection::Mark, right: projection::Mark, same_folder: bool) -> bool {
        if left.end != right.start || left.start == left.end || right.start == right.end {
            return false;
        }
        let before = &self.day.lanes[left.lane];
        let after = &self.day.lanes[right.lane];
        (same_folder || left.lane == right.lane)
            && !interval_at(&before.unknown, left.end.saturating_sub(1))
            && !interval_at(&after.unknown, right.start)
    }

    fn bar_bounds(&self, row: usize, index: usize) -> BarBounds {
        let track = &self.layout.rows[row];
        let marks = &track.marks;
        let mark = marks[index];
        let folded = track.heading.as_ref().is_some_and(|h| h.folder && !h.open);
        let right = self.left + self.chart.viewport;
        let x = self.chart.x(mark.start).clamp(self.left, right);
        let cap_left = mark.start >= self.chart.start
            && index
                .checked_sub(1)
                .is_none_or(|j| !self.joined(marks[j], mark, folded));
        let cap_right = mark.end <= self.chart.end
            && marks
                .get(index + 1)
                .is_none_or(|&next| !self.joined(mark, next, folded));
        let end = self.chart.x(mark.end).min(right);
        let next_x = marks
            .get(index + 1)
            .map_or(right, |m| self.chart.x(m.start).min(right));
        let minimum: f32 = if cap_left && cap_right { 4. } else { 1. };
        let width = (end - x).max(minimum.min((next_x - x).max(1.)));
        BarBounds {
            left: x.min(right - width),
            width,
            cap_left,
            cap_right,
        }
    }

    fn mark(&self, row: usize, ordinal: usize, bounds: BarBounds) -> Option<AnyElement> {
        let BarBounds {
            left: x,
            width,
            cap_left,
            cap_right,
        } = bounds;
        let mark = self.layout.rows[row].marks[ordinal];
        if mark.end < self.chart.start || mark.start > self.chart.observed || width <= 0. {
            return None;
        }
        let p = self.p;
        let lane = &self.day.lanes[mark.lane];
        let visit = &lane.visits[mark.visit];
        let a = mark.start.max(self.chart.start);
        let b = mark.end.min(self.chart.observed).max(a);
        let icon = (self.resolve_icon)(visit);
        let color = page_color(visit, &icon, &self.icon_colors, &p);
        let title = label(visit);
        let mut ranges: Vec<(i64, i64, Evidence)> = Vec::new();
        for pair in evidence_boundaries(lane, visit, a, b).windows(2) {
            let (start, end) = (pair[0], pair[1]);
            let e = evidence_at(lane, visit, start);
            if let Some((_, last_end, prev)) = ranges.last_mut()
                && *prev == e
            {
                *last_end = end;
            } else {
                ranges.push((start, end, e));
            }
        }
        if ranges.is_empty() {
            ranges.push((a, b, evidence_at(lane, visit, a)));
        }
        let only_unknown = ranges.iter().all(|&(_, _, e)| e == Evidence::Unknown);
        if only_unknown && !(a <= visit.at && visit.at <= b) {
            return None;
        }
        let selected = self.selected == Some(lane.id.as_str());
        let stroke_width = px(if selected { 2. } else { 1. });
        let (top, height) = self.track_band(row);
        let radius = (height * 0.5).min(BAR_RADIUS).min(width * 0.5);
        let mut band = div()
            .id(format!("history-timeline-mark-{row}-{ordinal}"))
            .a11y_button(format!("{} at {}. Inspect history", title, clock(visit.at)))
            .focusable()
            .tab_index(0)
            .debug_selector(move || format!("history-timeline-visit-{}-{}", mark.lane, mark.visit))
            .absolute()
            .left(px(x))
            .top(px(top))
            .w(px(width))
            .h(px(height))
            .when(cap_left, |s| s.rounded_l(px(radius)))
            .when(cap_right, |s| s.rounded_r(px(radius)))
            .cursor_pointer();
        let mut unknown = Vec::new();
        let at_x = self.chart.x(a);
        for (i, (start, end, evidence)) in ranges.iter().copied().enumerate() {
            let begin = if i == 0 {
                0.
            } else {
                (self.chart.x(start) - at_x).clamp(0., width)
            };
            let finish = if i + 1 == ranges.len() {
                width
            } else {
                (self.chart.x(end) - at_x).clamp(begin, width)
            };
            if finish <= begin {
                continue;
            }
            let mut block = div()
                .absolute()
                .left(px(begin))
                .w(px(finish - begin))
                .top_0()
                .bottom_0();
            if evidence == Evidence::Unknown {
                if finish - begin >= 1. {
                    unknown.push((begin, finish - begin));
                }
                if (start..=end).contains(&visit.at) {
                    block = block.child(
                        div()
                            .h_full()
                            .w(px((finish - begin).min(4.)))
                            .rounded(px(radius))
                            .bg(color)
                            .when(selected, |s| {
                                s.border(stroke_width).border_color(p.text_secondary)
                            }),
                    );
                }
            } else {
                let (fill, stroke) = match evidence {
                    Evidence::Page => (page_fill(color, false, &p), 0.52),
                    Evidence::Asleep => (page_fill(color, true, &p), 0.19),
                    Evidence::Inferred => (color.opacity(if p.dark { 0.17 } else { 0.13 }), 0.29),
                    _ => (p.card.blend(color.opacity(0.10)), 0.26),
                };
                let left = if i == 0 {
                    cap_left
                } else {
                    ranges[i - 1].2 == Evidence::Unknown
                };
                let right = if i + 1 == ranges.len() {
                    cap_right
                } else {
                    ranges[i + 1].2 == Evidence::Unknown
                };
                let radius = radius.min((finish - begin) * 0.5);
                block = block
                    .bg(fill)
                    .border_y(stroke_width)
                    .border_color(if selected {
                        p.text_secondary
                    } else {
                        color.opacity(stroke)
                    })
                    .when(left, |s| s.rounded_l(px(radius)).border_l(stroke_width))
                    .when(right, |s| s.rounded_r(px(radius)).border_r(stroke_width));
            }
            band = band.child(block);
        }
        let preview = self.hover_card(mark, icon);
        let seek = self.on_seek.clone();
        let inspect = self.on_inspect.clone();
        let id = lane.id.clone();
        let at = visit
            .at
            .max(mark.start)
            .clamp(self.chart.start, self.chart.observed);
        band = band
            .on_click(move |_, _, cx| {
                seek(at, cx);
                inspect(id.clone(), cx);
                cx.stop_propagation();
            })
            .when(self.allow_hover, |s| {
                s.hoverable_tooltip(preview)
                    .tooltip_show_delay(Duration::from_millis(200))
            });
        for (i, (left, span)) in unknown.into_iter().enumerate() {
            band = band.child(
                div()
                    .id(("history-unobserved-span", i))
                    .absolute()
                    .left(px(left))
                    .w(px(span))
                    .h_full()
                    .on_click(|_, _, cx| cx.stop_propagation()),
            );
        }
        Some(band.into_any_element())
    }

    fn page_caption(&self, row: usize, mark: projection::Mark, x: f32, width: f32) -> AnyElement {
        let (top, height) = self.track_band(row);
        let visit = &self.day.lanes[mark.lane].visits[mark.visit];
        div()
            .absolute()
            .left(px(x + 5.))
            .top(px(top))
            .w(px((width - 10.).max(0.)))
            .h(px(height))
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(px(5.))
            .child(render_favicon(&(self.resolve_icon)(visit), 14., &self.p))
            .when(width > 36., |s| {
                s.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(TITLE_SIZE))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(self.p.text)
                        .child(label(visit)),
                )
            })
            .into_any_element()
    }

    fn short_caption(
        &self,
        row: usize,
        marks: &[projection::Mark],
        left: f32,
        width: f32,
    ) -> Option<AnyElement> {
        if width < 24. {
            return None;
        }
        let (top, band_height) = self.track_band(row);
        let first = marks.first()?;
        let lane = &self.day.lanes[first.lane];
        let visit = &lane.visits[first.visit];
        let icon = (self.resolve_icon)(visit);
        let p = self.p;
        let mut title = label(visit);
        if marks
            .iter()
            .any(|m| self.day.lanes[m.lane].visits[m.visit].title != visit.title)
        {
            let site = host_label(&visit.url);
            if !site.is_empty() {
                title = site.into();
            }
        }
        let preview = self.hover_card(*first, icon.clone());
        let at = first.start.clamp(self.chart.start, self.chart.observed);
        let id = lane.id.clone();
        let seek = self.on_seek.clone();
        let inspect = self.on_inspect.clone();
        Some(
            div()
                .id(format!(
                    "history-short-title-{row}-{}-{}",
                    first.lane, first.visit
                ))
                .absolute()
                .left(px(left))
                .top(px(top + 1.))
                .w(px(width))
                .h(px(band_height - 2.))
                .flex()
                .items_center()
                .gap(px(5.))
                .px(px(4.))
                .rounded(px(5.))
                .cursor_pointer()
                .hover(move |s| s.bg(p.row_hover))
                .child(render_favicon(&icon, 14., &p))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(TITLE_SIZE))
                        .text_color(p.text)
                        .font_weight(FontWeight::MEDIUM)
                        .child(title),
                )
                .on_click(move |_, _, cx| {
                    seek(at, cx);
                    inspect(id.clone(), cx);
                    cx.stop_propagation();
                })
                .when(self.allow_hover, |s| {
                    s.hoverable_tooltip(preview)
                        .tooltip_show_delay(Duration::from_millis(200))
                })
                .into_any_element(),
        )
    }

    fn rows(&self) -> Vec<AnyElement> {
        let mut items = Vec::new();
        let right = self.left + self.chart.viewport;
        for (row, track) in self
            .layout
            .rows
            .iter()
            .enumerate()
            .take(self.last_row)
            .skip(self.first_row)
        {
            let folder = track.heading.as_ref().filter(|h| h.folder);
            let start = track.marks.partition_point(|m| m.end < self.chart.start);
            let stop = track
                .marks
                .partition_point(|m| m.start <= self.chart.observed);
            if start >= stop {
                continue;
            }
            let marks = &track.marks;
            let folded = folder.is_some_and(|h| !h.open);
            let caption_left = if folded {
                self.chart.x(marks[start].start).max(self.left)
            } else {
                self.left
            };
            let caption_right = if folded {
                self.chart.x(marks[stop - 1].end).min(right)
            } else {
                right
            };
            for n in start..stop {
                items.extend(self.mark(row, n, self.bar_bounds(row, n)));
            }

            let mut i = start;
            let mut previous_right = caption_left;
            while i < stop {
                let first = i;
                let m = marks[first];
                let visit = &self.day.lanes[m.lane].visits[m.visit];
                let x = self.chart.x(m.start).max(self.left);
                i += 1;
                while i < stop
                    && self.joined(marks[i - 1], marks[i], folded)
                    && self.day.lanes[marks[i].lane].visits[marks[i].visit].url == visit.url
                {
                    i += 1;
                }
                let lane = &self.day.lanes[m.lane];
                let at = m.start.max(self.chart.start);
                let mut end = self.chart.x(marks[i - 1].end).min(right);
                let unknown = lane.unknown.partition_point(|&(_, until)| until <= at);
                let label_end = lane
                    .unknown
                    .get(unknown)
                    .map_or(end, |&(since, _)| end.min(self.chart.x(since)));
                if label_end - x >= 22. {
                    items.push(self.page_caption(row, m, x, label_end - x));
                    previous_right = end;
                    continue;
                }
                if end - x >= 22. || interval_at(&lane.unknown, at) {
                    previous_right = end;
                    continue;
                }
                let site = ardia_state::omnibox::url::host_of(&visit.url);
                while i < stop && !site.is_empty() {
                    let next = marks[i];
                    let next_end = self.chart.x(next.end).min(right);
                    if self.chart.x(next.start) - end > 100.
                        || next_end - self.chart.x(next.start) >= 22.
                        || ardia_state::omnibox::url::host_of(
                            &self.day.lanes[next.lane].visits[next.visit].url,
                        ) != site
                    {
                        break;
                    }
                    end = next_end;
                    i += 1;
                }
                end = end.max(x + 4.);
                let next = marks
                    .get(i)
                    .map_or(caption_right, |m| self.chart.x(m.start).min(caption_right));
                let after = (next - end - 4.).max(0.);
                let before = (x - previous_right - 4.).max(0.);
                let (label_x, width) = if after >= 95. || after >= before {
                    (end + 3., after.min(160.))
                } else {
                    let width = before.min(160.);
                    (x - width - 3., width)
                };
                items.extend(self.short_caption(row, &marks[first..i], label_x, width));
                previous_right = if label_x >= end && width >= 24. {
                    label_x + width
                } else {
                    end
                };
            }
        }
        items
    }

    fn section_y(&self, row: usize, next: Option<usize>, top: f32) -> f32 {
        let next_y = next.map_or(f32::INFINITY, |r| self.layout.row_y(r));
        self.layout
            .row_y(row)
            .max(top + SECTION_INSET)
            .min(next_y - SECTION_HEIGHT - SECTION_INSET)
    }

    fn section_headers(&self, top: f32, height: f32) -> Vec<AnyElement> {
        let sections = &self.layout.sections;
        sections
            .iter()
            .enumerate()
            .filter_map(|(i, &row)| {
                let y = self.section_y(row, sections.get(i + 1).copied(), top);
                if y + SECTION_HEIGHT <= top || y >= top + height {
                    return None;
                }
                let header = self.layout.rows[row].heading.as_ref()?;
                Some(self.row_toggle(
                    row,
                    self.left + SECTION_INSET,
                    y,
                    (self.chart.viewport - 2. * SECTION_INSET).max(0.),
                    header,
                    None,
                ))
            })
            .collect()
    }

    fn terminals(&self) -> Vec<AnyElement> {
        let mut out = Vec::new();
        for row in self.first_row..self.last_row {
            let track = &self.layout.rows[row];
            if track.heading.is_some() {
                continue;
            }
            let first = track.marks.partition_point(|m| m.end < self.chart.start);
            let mut previous_end = None;
            let mut caption_right = self.left;
            for mark in track.marks[first..]
                .iter()
                .take_while(|m| m.start <= self.chart.observed)
            {
                let lane = &self.day.lanes[mark.lane];
                let Some(outcome) = lane.outcome else {
                    continue;
                };
                if lane.end != Some(mark.end)
                    || mark.end > self.chart.observed
                    || previous_end == Some((mark.lane, mark.end))
                {
                    continue;
                }
                previous_end = Some((mark.lane, mark.end));
                let symbol = if outcome == "Archived" { "▣" } else { "×" };
                let full_width = if outcome == "Archived" { 59. } else { 47. };
                let right = self
                    .chart
                    .x(mark.end)
                    .max(self.left + 9.)
                    .min(self.left + self.chart.viewport);
                let available = right - caption_right;
                if available < 9. {
                    continue;
                }
                let (label, width) = if available >= full_width {
                    (format!("{symbol} {outcome}"), full_width)
                } else {
                    (symbol.to_owned(), 9.)
                };
                out.push(
                    div()
                        .absolute()
                        .left(px(right - width))
                        .top(px(self.layout.row_y(row) + BAND))
                        .h(px(11.))
                        .w(px(width))
                        .flex()
                        .items_center()
                        .justify_end()
                        .text_color(self.p.text_secondary)
                        .text_size(px(9.))
                        .whitespace_nowrap()
                        .child(label)
                        .into_any_element(),
                );
                caption_right = right + 2.;
            }
        }
        out
    }

    fn dots(&self) -> Vec<AnyElement> {
        let mut dots = std::collections::HashMap::<usize, bool>::new();
        let at = self.playhead;
        if !(self.chart.start..=self.chart.observed).contains(&at) {
            return Vec::new();
        }
        for (row, track) in self
            .layout
            .rows
            .iter()
            .enumerate()
            .take(self.last_row)
            .skip(self.first_row)
        {
            let stop = track.marks.partition_point(|m| m.start <= at);
            let Some(m) = stop
                .checked_sub(1)
                .and_then(|i| track.marks.get(i))
                .filter(|m| at <= m.end)
            else {
                continue;
            };
            let lane = &self.day.lanes[m.lane];
            let page = &lane.visits[m.visit];
            if lane.outcome.is_some() && lane.end == Some(at) || interval_at(&lane.unknown, at) {
                continue;
            }
            dots.insert(
                row,
                page.at == at || evidence_at(lane, page, at) == Evidence::Page,
            );
        }
        let p = self.p;
        dots.into_iter()
            .map(|(row, recorded)| {
                div()
                    .absolute()
                    .left(px(self.chart.viewport * 0.5 - 3.))
                    .top(px(self.track_band(row).0 + self.track_band(row).1 / 2. - 3.))
                    .size(px(7.))
                    .rounded_full()
                    .bg(if recorded { p.destructive } else { p.card })
                    .border(px(if recorded { 1. } else { 1.5 }))
                    .border_color(if recorded { p.card } else { p.destructive })
                    .into_any_element()
            })
            .collect()
    }

    fn connectors(&self) -> AnyElement {
        let first = self
            .layout
            .links
            .partition_point(|link| link.at < self.chart.start);
        let segments: Vec<_> = self.layout.links[first..]
            .iter()
            .take_while(|link| link.at <= self.chart.observed)
            .filter_map(|link| {
                let a = link.from.row;
                let b = link.to.row;
                if a.max(b) < self.first_row
                    || a.min(b) >= self.last_row
                    || self.layout.rows[b].marks[link.to.mark].start > self.chart.observed
                {
                    return None;
                }
                let source = self.bar_bounds(a, link.from.mark);
                let target = self.bar_bounds(b, link.to.mark);
                let at = self.chart.x(link.at);
                let (top_a, height_a) = self.track_band(a);
                let (top_b, height_b) = self.track_band(b);
                let y1 = top_a + if a < b { height_a } else { 0. };
                let y2 = top_b + if b < a { height_b } else { 0. };
                let radius = BAR_RADIUS.min(source.width * 0.5);
                let left = source.left + if source.cap_left { radius } else { 0. };
                let right = source.left + source.width - if source.cap_right { radius } else { 0. };
                if !link.opens_tab {
                    return Some((
                        at.clamp(left, right.max(left)),
                        y1,
                        at.clamp(target.left, target.left + target.width),
                        y2,
                        None,
                    ));
                }
                let x1 = at.min(target.left - 13.).clamp(left, right.max(left));
                if x1 <= target.left - 7. {
                    return Some((x1, y1, target.left, top_b + height_b / 2., Some(true)));
                }
                let x2 = target.left + target.width / 2.;
                let x1 = if (x2 - left).abs() >= (x2 - right).abs() {
                    left
                } else {
                    right
                };
                let x1 = if (x1 - x2).abs() < 0.5 {
                    source.left
                } else {
                    x1
                };
                Some((x1, y1, x2, y2, Some(false)))
            })
            .collect();
        let ink = self.p.text_secondary;
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let pos = |x, y| bounds.origin + point(px(x), px(y));
                let mut moves = gpui::PathBuilder::stroke(px(1.));
                let mut branches = gpui::PathBuilder::stroke(px(1.25));
                for &(x1, y1, x2, y2, vertical_first) in &segments {
                    let origin = pos(x1, y1);
                    if let Some(vertical_first) = vertical_first {
                        let dx = x2 - x1;
                        let dy = y2 - y1;
                        let bend = 5_f32.min(dx.abs() * 0.5).min(dy.abs() * 0.5);
                        let rx = dx.signum() * bend;
                        let ry = dy.signum() * bend;
                        branches.move_to(origin);
                        if vertical_first {
                            branches.line_to(pos(x1, y2 - ry));
                            branches.curve_to(pos(x1 + rx, y2), pos(x1, y2));
                            branches.line_to(pos(x2, y2));
                            branches.move_to(pos(x2 - 4., y2 - 3.));
                            branches.line_to(pos(x2, y2));
                            branches.line_to(pos(x2 - 4., y2 + 3.));
                        } else {
                            branches.line_to(pos(x2 - rx, y1));
                            branches.curve_to(pos(x2, y1 + ry), pos(x2, y1));
                            branches.line_to(pos(x2, y2));
                            let arrow = dy.signum() * 4.;
                            branches.move_to(pos(x2 - 3., y2 - arrow));
                            branches.line_to(pos(x2, y2));
                            branches.line_to(pos(x2 + 3., y2 - arrow));
                        }
                    } else {
                        moves.move_to(origin);
                        moves.line_to(pos(x2, y2));
                    }
                    window.paint_quad(
                        gpui::fill(
                            gpui::Bounds::new(pos(x1 - 1.5, y1 - 1.5), gpui::size(px(3.), px(3.))),
                            ink.opacity(0.78),
                        )
                        .corner_radii(px(1.5)),
                    );
                }
                if let Ok(path) = moves.build() {
                    window.paint_path(path, ink.opacity(0.45));
                }
                if let Ok(path) = branches.build() {
                    window.paint_path(path, ink.opacity(0.72));
                }
            },
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }
}

fn elapsed_label(ms: i64) -> String {
    let minutes = ms / MINUTE;
    let (hours, remainder) = (minutes / 60, minutes % 60);
    if hours >= 24 {
        format!("{}d {}h", hours / 24, hours % 24)
    } else if hours > 0 {
        format!("{hours}h {remainder}m")
    } else if minutes > 0 {
        format!("{minutes}m")
    } else {
        format!("{}s", ms / 1_000)
    }
}

fn grid(chart: &Chart, top: f32, screen: f32, p: &Palette) -> AnyElement {
    let ticks = chart.ticks();
    let chart = chart.clone();
    let major_ink = p.text_secondary.opacity(0.24);
    let minor_ink = p.text_secondary.opacity(0.16);
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let mut lines = gpui::PathBuilder::stroke(px(1.));
            let bottom = (top + screen).min(points(bounds.size.height));
            let top_y = bounds.top() + px(top);
            let height = px((bottom - top).max(0.));
            for (at, major) in ticks {
                let x = bounds.left() + px(chart.x(at));
                if major {
                    window.paint_quad(gpui::fill(
                        gpui::Bounds::new(point(x, top_y), gpui::size(px(1.), height)),
                        major_ink,
                    ));
                } else {
                    let mut y = top - top.rem_euclid(6.);
                    while y < bottom {
                        lines.move_to(point(x, bounds.top() + px(y)));
                        lines.line_to(point(x, bounds.top() + px(y + 1.5)));
                        y += 6.;
                    }
                }
            }
            if let Ok(path) = lines.build() {
                window.paint_path(path, minor_ink);
            }
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

fn ruler(
    chart: &Chart,
    playhead: i64,
    seek: Seek,
    p: &Palette,
    allow_hover: bool,
    window: &Window,
) -> AnyElement {
    let marks = ruler::marks(chart, playhead, p, allow_hover, window);
    let keyboard = chart.clone();
    div()
        .id("history-timeline-ruler")
        .debug_selector(|| "history-timeline-ruler".into())
        .relative()
        .overflow_hidden()
        .focusable()
        .tab_index(0)
        .a11y(
            Role::Slider,
            format!(
                "Timeline centered on {}. Drag to pan.",
                chart.tick_label(playhead)
            ),
        )
        .w_full()
        .flex_none()
        .h(px(ruler::HEIGHT))
        .bg(if p.dark {
            p.panel
        } else {
            p.card.blend(p.text_secondary.opacity(0.055))
        })
        .border_b(px(1.))
        .border_color(p.divider)
        .children(marks)
        .on_key_down(move |event, win, cx| {
            let base = MINUTE.min(keyboard.major_tick());
            let step = if event.keystroke.modifiers.shift {
                15 * base
            } else {
                base
            };
            let at = match event.keystroke.key.as_str() {
                "left" => playhead.saturating_sub(step),
                "right" => playhead.saturating_add(step),
                "home" => keyboard.start,
                "end" => keyboard.end,
                _ => return,
            }
            .clamp(keyboard.axis.first, keyboard.axis.last);
            seek(at, cx);
            win.prevent_default();
            cx.stop_propagation();
        })
        .into_any_element()
}

fn overview(chart: &Chart, playhead: i64, graph: &Entity<GraphState>, p: &Palette) -> AnyElement {
    let axis = &chart.axis;
    let density = axis.density();
    let max = (density.iter().copied().max().unwrap_or(1).max(1) as f32).ln_1p();
    let (first, last) = (axis.first, axis.last);
    let extent = (last - first) as f64;
    let fraction = |at: i64| ((at - first) as f64 / extent).clamp(0., 1.) as f32;
    let frame = Rc::new(Cell::new(gpui::Bounds::<Pixels>::default()));
    let recorded = frame.clone();
    let pan_graph = graph.clone();
    let pan = move |x, start: bool, cx: &mut App| {
        let bounds = frame.get();
        let frac = (f64::from(f32::from(x - bounds.left()))
            / f64::from(f32::from(bounds.size.width).max(1.)))
        .clamp(0., 1.);
        let at = first + (frac * extent).round() as i64;
        pan_graph.update(cx, |s, cx| {
            let Some(chart) = s.chart() else { return };
            if start {
                s.overview_grab = Some(if (chart.start..=chart.end).contains(&at) {
                    at - chart.center()
                } else {
                    0
                });
            }
            if let Some(grab) = s.overview_grab {
                s.reveal_time(at.saturating_sub(grab));
                cx.notify();
            }
        });
    };
    let press = pan.clone();
    let key = graph.clone();
    let end = graph.clone();
    let outside = graph.clone();
    let slider = div()
        .id("history-timeline-overview-track")
        .a11y(Role::Slider, "Pan across browsing history")
        .focusable()
        .tab_index(0)
        .w_full()
        .h(px(20.))
        .relative()
        .overflow_hidden()
        .rounded(px(4.))
        .bg(p.field)
        .cursor_col_resize()
        .child(
            canvas(move |bounds, _, _| recorded.set(bounds), |_, _, _, _| {})
                .absolute()
                .inset_0(),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_end()
                .gap(px(1.))
                .p(px(1.))
                .children(density.into_iter().map(|n| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .h(px(1. + 14. * (n as f32).ln_1p() / max))
                        .rounded(px(0.75))
                        .bg(p.text_tertiary.opacity(0.46))
                })),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(gpui::relative(fraction(chart.start)))
                .w(gpui::relative(fraction(chart.end) - fraction(chart.start)))
                .min_w(px(2.))
                .rounded(px(4.))
                .bg(p.text_secondary.opacity(0.1))
                .border(px(1.))
                .border_color(p.text_secondary.opacity(0.65)),
        )
        .child(
            div()
                .absolute()
                .top(px(2.))
                .bottom(px(2.))
                .left(gpui::relative(fraction(playhead)))
                .w(px(1.5))
                .bg(p.destructive),
        )
        .on_mouse_down(MouseButton::Left, move |e, _, cx| {
            press(e.position.x, true, cx);
            cx.stop_propagation();
        })
        .on_mouse_move(move |e, _, cx| {
            if e.dragging() {
                pan(e.position.x, false, cx)
            }
        })
        .on_mouse_up(MouseButton::Left, move |_, _, cx| {
            end.update(cx, |s, cx| {
                if s.overview_grab.take().is_some() {
                    cx.notify();
                }
            })
        })
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
            outside.update(cx, |s, cx| {
                if s.overview_grab.take().is_some() {
                    cx.notify();
                }
            })
        })
        .on_key_down(move |e, w, cx| {
            let Some(chart) = key.read(cx).chart() else {
                return;
            };
            let at = match e.keystroke.key.as_str() {
                "left" => chart.at(chart.viewport * 0.25),
                "right" => chart.at(chart.viewport * 0.75),
                "home" => first,
                "end" => last,
                _ => return,
            };
            key.update(cx, |s, cx| {
                s.reveal_time(at);
                cx.notify();
            });
            w.prevent_default();
            cx.stop_propagation();
        });
    div()
        .id("history-timeline-overview")
        .flex_none()
        .h(px(32.))
        .px(px(12.))
        .flex()
        .items_center()
        .gap(px(8.))
        .border_t(px(1.))
        .border_color(p.divider)
        .text_size(px(10.))
        .text_color(p.text_secondary)
        .child(formatted_clock(first, "%b %-d"))
        .child(div().flex_1().min_w_0().child(slider))
        .child(formatted_clock(last, "%b %-d"))
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
pub fn render(
    day: &Rc<TimelineSlice>,
    playhead: i64,
    selected: Option<&str>,
    graph: &Entity<GraphState>,
    p: &Palette,
    on_seek: Seek,
    on_inspect: Inspect,
    resolve_icon: ResolveIcon<'_>,
    folder_icon: FolderIcon<'_>,
    on_open: OpenVisit,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(chart) = graph.read(cx).chart() else {
        return div().into_any_element();
    };
    let (scroll, layout, icon_colors, layout_changed) = graph.update(cx, |state, _| {
        let layout_changed = state
            .layout
            .as_ref()
            .is_none_or(|old| !Rc::ptr_eq(&old.day, day));
        if layout_changed {
            state.layout = Some(Rc::new(LaneLayout::new(day, &state.folds)));
        }
        let layout = state.layout.as_ref().unwrap().clone();
        state.position_focus(&layout);
        (
            state.scroll.clone(),
            layout,
            state.icon_colors.clone(),
            layout_changed,
        )
    });
    let viewport_height = points(scroll.bounds().size.height);
    let screen = if viewport_height > 0.0 {
        viewport_height
    } else {
        points(window.viewport_size().height)
    };
    let height = (layout.row_y(layout.rows.len()) + TOP).max(screen);
    let top = (-points(scroll.offset().y)).clamp(0.0, (height - screen).max(0.0));
    let allow_hover = graph.update(cx, |state, _| {
        let viewport = HoverViewport {
            start: chart.start,
            end: chart.end,
            top,
            bounds: scroll.bounds(),
        };
        let moved = state.hover_viewport.as_ref() != Some(&viewport) || layout_changed;
        state.hover_viewport = Some(viewport);
        if moved {
            window.request_animation_frame();
        }
        !moved && !state.dragging_canvas() && state.overview_grab.is_none()
    });
    let start_row = layout.row_for_y(top);
    let last_row = (layout.row_for_y(top + screen) + 2).min(layout.rows.len());
    let drawing = Drawing {
        chart: chart.clone(),
        day,
        layout: &layout,
        graph: graph.clone(),
        on_open,
        left: 0.,
        first_row: start_row.saturating_sub(1),
        last_row,
        allow_hover,
        playhead,
        selected,
        selected_folder: graph.read(cx).selected_folder.clone(),
        resolve_icon,
        folder_icon,
        icon_colors,
        on_seek: on_seek.clone(),
        on_inspect,
        p: *p,
    };
    let graph_view = graph.clone();
    let measured = canvas(
        move |bounds, win, app| {
            let width = points(bounds.size.width);
            if graph_view
                .read(app)
                .width
                .is_some_and(|current| (current - width).abs() < 0.5)
            {
                return;
            }
            win.on_next_frame(move |win, app| {
                graph_view.update(app, |state, cx| {
                    state.width = Some(width);
                    cx.notify();
                });
                win.refresh();
            });
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0();
    let (folder_boxes, folder_headers) = drawing.folders(top, screen, window);
    let stage = div()
        .id("history-timeline-stage")
        .relative()
        .flex_none()
        .w_full()
        .h(px(height))
        .child(grid(&chart, top, screen, p))
        .children(folder_boxes)
        .child(drawing.connectors())
        .children(drawing.rows())
        .children(drawing.terminals())
        .child(vertical_line(
            chart.viewport * 0.5,
            0.,
            height,
            p.destructive,
        ))
        .children(drawing.dots())
        .children(folder_headers)
        .children(drawing.section_headers(top, screen));
    div()
        .id("history-timeline-graph")
        .debug_selector(|| "history-timeline-graph".into())
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .bg(if p.dark {
            p.card
        } else {
            p.card.blend(p.text_secondary.opacity(0.025))
        })
        .border_t(px(1.0))
        .border_color(p.divider)
        .on_pinch(interaction::pinch_handler(graph.clone()))
        .child(measured)
        .child(
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(ruler(&chart, playhead, on_seek, p, allow_hover, window))
                .child(
                    div()
                        .id("history-timeline-scroll")
                        .relative()
                        .min_h_0()
                        .min_w_0()
                        .flex_1()
                        .overflow_hidden()
                        .overflow_y_scroll()
                        .track_scroll(&scroll)
                        .child(stage),
                )
                .child(interaction::gesture_layer(graph)),
        )
        .child(overview(&chart, playhead, graph, p))
        .into_any_element()
}
