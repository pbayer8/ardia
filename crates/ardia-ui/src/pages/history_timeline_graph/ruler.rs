use gpui::{
    AnyElement, Div, FontWeight, Hsla, IntoElement, ParentElement, SharedString, Styled, TextRun,
    Window, div, prelude::*,
};

use super::axis::Chart;
use super::{elapsed_label, formatted_clock, vertical_line};
use crate::look::Palette;
use crate::pages::history_model::day_start;
use crate::primitives::controls::tooltip;
use crate::scale::{points, px};

pub(super) const HEIGHT: f32 = 34.;
const LABEL_TOP: f32 = 4.;
const LABEL_HEIGHT: f32 = 19.;
const GAP: f32 = 5.;

#[derive(Clone, Copy)]
struct Slot {
    left: f32,
    width: f32,
}

impl Slot {
    fn centered(at: f32, width: f32, viewport: f32) -> Self {
        let width = width.min(viewport);
        Self {
            left: (at - 0.5 * width).clamp(0., viewport - width),
            width,
        }
    }

    fn right(self) -> f32 {
        self.left + self.width
    }

    fn fits(self, others: &[Self]) -> bool {
        others
            .iter()
            .all(|s| self.right() + GAP <= s.left || s.right() + GAP <= self.left)
    }

    fn label(self, text: String, ink: Hsla, weight: FontWeight) -> Div {
        div()
            .absolute()
            .left(px(self.left))
            .top(px(LABEL_TOP))
            .w(px(self.width))
            .h(px(LABEL_HEIGHT))
            .flex()
            .items_center()
            .justify_center()
            .whitespace_nowrap()
            .text_size(px(10.))
            .text_color(ink)
            .font_weight(weight)
            .child(text)
    }
}

fn width(text: &str, weight: FontWeight, window: &Window) -> f32 {
    text_width(text, 10., weight, window) + 2.
}

pub(super) fn text_width(text: &str, size: f32, weight: FontWeight, window: &Window) -> f32 {
    let mut font = window.text_style().font();
    font.weight = weight;
    let run = TextRun {
        len: text.len(),
        font,
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(text.to_owned().into(), px(size), &[run], None);
    points(line.width).ceil()
}

pub(super) fn marks(
    chart: &Chart,
    playhead: i64,
    p: &Palette,
    allow_hover: bool,
    window: &Window,
) -> Vec<AnyElement> {
    let mut marks = Vec::new();
    let mut labels = Vec::<Slot>::new();
    let first = chart.axis.first.max(chart.start);
    let last = chart.axis.last.min(chart.end);
    let left = chart.x(first).max(0.);
    let right = chart.x(last).min(chart.viewport);
    let play = (chart.start..=chart.end).contains(&playhead).then(|| {
        let time = chart.tick_label(playhead);
        let text = if playhead == day_start(playhead) || time == "00:00" || time == "00:00:00" {
            formatted_clock(playhead, "%a, %b %-d")
        } else {
            time
        };
        let slot = Slot::centered(
            chart.viewport * 0.5,
            width(&text, FontWeight::SEMIBOLD, window) + 9.,
            chart.viewport,
        );
        labels.push(slot);
        (slot, text)
    });
    let ticks = chart.ticks();
    for &(at, major) in &ticks {
        let height = if major { 8. } else { 4. };
        marks.push(
            vertical_line(chart.x(at), HEIGHT - height, height, p.divider).into_any_element(),
        );
    }
    for (day, next) in chart.local_days() {
        let (x, end) = (chart.x(day).max(left), chart.x(next).min(right));
        if (first..=last).contains(&day) {
            marks.push(
                vertical_line(x, HEIGHT - 12., 12., p.text_secondary.opacity(0.65))
                    .into_any_element(),
            );
        }
        if end - x < 18.
            || play.as_ref().is_some_and(|(_, text)| {
                day_start(playhead) == day && text == &formatted_clock(playhead, "%a, %b %-d")
            })
        {
            continue;
        }
        for format in ["%a, %b %-d", "%b %-d", "%-d"] {
            let text = formatted_clock(day, format);
            let w = width(&text, FontWeight::SEMIBOLD, window);
            let centered = Slot::centered(x, w, chart.viewport);
            let leading = Slot {
                left: (x + 2.).min((chart.viewport - w).max(0.)),
                width: w,
            };
            let after_playhead = play.as_ref().and_then(|(tag, _)| {
                ((tag.left..=tag.right() + GAP).contains(&x) || tag.left - x <= w && x <= tag.left)
                    .then_some(Slot {
                        left: tag.right() + GAP,
                        width: w,
                    })
            });
            let candidate = [centered, leading]
                .into_iter()
                .chain(after_playhead)
                .find(|slot| slot.left >= left && slot.right() <= end && slot.fits(&labels));
            if let Some(slot) = candidate {
                labels.push(slot);
                marks.push(
                    slot.label(text, p.text, FontWeight::SEMIBOLD)
                        .into_any_element(),
                );
                break;
            }
        }
    }
    for gap in chart.axis.gaps(chart.start, chart.end) {
        let start = chart.x(gap.start).max(left);
        let end = chart.x(gap.end).min(right);
        let center = (start + end) * 0.5;
        let length = elapsed_label(gap.end - gap.start);
        let tip = format!(
            "No recorded activity · {} – {} · {length}",
            formatted_clock(gap.start, "%b %-d %H:%M"),
            formatted_clock(gap.end, "%b %-d %H:%M")
        );
        let marker_width = (end - start).max(11.).min((right - left).max(0.));
        let marker = Slot {
            left: (center - marker_width * 0.5).clamp(left, (right - marker_width).max(left)),
            width: marker_width,
        };
        marks.push(
            div()
                .id(SharedString::from(format!(
                    "history-time-gap:{}",
                    gap.start
                )))
                .absolute()
                .left(px(marker.left))
                .w(px(marker.width))
                .bottom_0()
                .h(px(10.))
                .overflow_hidden()
                .rounded(px(2.))
                .bg(p.panel.blend(p.text_tertiary.opacity(0.15)))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(9.))
                .text_color(p.text_secondary)
                .when(allow_hover, |marker| marker.tooltip(tooltip(tip.into(), p)))
                .child("//")
                .into_any_element(),
        );
        let slot = Slot::centered(
            center,
            width(&length, FontWeight::MEDIUM, window) + 6.,
            chart.viewport,
        );
        if slot.left >= start && slot.right() <= end && slot.fits(&labels) {
            labels.push(slot);
            marks.push(
                slot.label(length, p.text_secondary, FontWeight::MEDIUM)
                    .into_any_element(),
            );
        }
    }
    for (at, major) in ticks {
        if !major || at == day_start(at) {
            continue;
        }
        let text = chart.tick_label(at);
        if text == "00:00" || text == "00:00:00" {
            continue;
        }
        let w = width(&text, FontWeight::MEDIUM, window);
        let x = chart.x(at);
        let slot = Slot {
            left: x - 0.5 * w,
            width: w,
        };
        if slot.left >= left + 1. && slot.right() <= right - 1. && slot.fits(&labels) {
            labels.push(slot);
            marks.push(
                slot.label(text, p.text_secondary, FontWeight::MEDIUM)
                    .into_any_element(),
            );
        }
    }
    if let Some((slot, text)) = play {
        marks.push(
            vertical_line(
                chart.viewport * 0.5,
                LABEL_TOP + LABEL_HEIGHT,
                HEIGHT - LABEL_TOP - LABEL_HEIGHT,
                p.destructive,
            )
            .into_any_element(),
        );
        marks.push(
            slot.label(text, gpui::white(), FontWeight::SEMIBOLD)
                .rounded(px(5.))
                .bg(p.destructive)
                .into_any_element(),
        );
    }
    marks
}
