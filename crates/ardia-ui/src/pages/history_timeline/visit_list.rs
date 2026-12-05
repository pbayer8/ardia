use std::rc::Rc;

use gpui::{
    AnyElement, App, Div, FontWeight, IntoElement, ParentElement, ScrollHandle, SharedString,
    Styled, Window, div, prelude::*,
};

use super::super::history_model::day_start;
use super::super::history_timeline_model::{Timeline, TimelineSlice};
use super::{TimelineView, date_label, detail_visit};
use crate::look::Palette;
use crate::primitives::tokens::type_size;
use crate::primitives::virtual_list::{VirtualItem, owned_scroll_handle, virtual_list};
use crate::scale::{points, px};

const GUTTER: f32 = 87.;
const VISIT_HEIGHT: f32 = 29.;

fn date_marker(day: i64, top: f32, p: &Palette) -> Div {
    div()
        .absolute()
        .left(px(4.))
        .top(px(top))
        .w(px(GUTTER - 8.))
        .h(px(VISIT_HEIGHT))
        .flex()
        .items_center()
        .text_size(px(type_size::small()))
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.text_secondary)
        .child(date_label(day, "%a, %b %-d"))
}

fn dates(list: &DatedRows, height: f32, at: impl Fn(usize) -> i64, p: &Palette) -> Div {
    let gutter = div().absolute().inset_0().overflow_hidden();
    if list.count == 0 {
        return gutter;
    }
    let max = (list.count as f32 * VISIT_HEIGHT - height).max(0.);
    let scroll = (-points(list.scroll.offset().y)).clamp(0., max);
    let first = ((scroll / VISIT_HEIGHT).floor() as usize).min(list.count - 1);
    let end = (((scroll + height) / VISIT_HEIGHT).ceil() as usize).min(list.count);
    let first_day = day_start(at(first));
    let mut prior = first_day;
    let mut sticky_top = 0_f32;
    let mut gutter = gutter;
    for i in first + 1..end {
        let day = day_start(at(i));
        if day != prior {
            let top = i as f32 * VISIT_HEIGHT - scroll;
            if prior == first_day {
                sticky_top = sticky_top.min(top - VISIT_HEIGHT);
            }
            gutter = gutter.child(date_marker(day, top, p));
            prior = day;
        }
    }
    gutter.child(date_marker(first_day, sticky_top, p))
}

pub(super) struct DatedRows {
    pub id: SharedString,
    pub count: usize,
    pub max_rows: usize,
    pub scroll: ScrollHandle,
}

pub(super) fn dated_rows(
    view: &TimelineView,
    list: DatedRows,
    at: impl Fn(usize) -> i64,
    mut row: impl FnMut(usize, &mut Window, &mut App) -> AnyElement,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let height = list.count.min(list.max_rows) as f32 * VISIT_HEIGHT;
    let rows = virtual_list(list.id.clone(), &list.scroll)
        .items_with(0, list.count, |i| {
            VirtualItem::new(i.to_string(), VISIT_HEIGHT)
        })
        .scope(view.window.to_string())
        .viewport_hint(height)
        .render(|i, _| {
            div()
                .w_full()
                .h(px(VISIT_HEIGHT))
                .pl(px(GUTTER))
                .child(row(i, window, cx))
                .into_any_element()
        });
    div()
        .relative()
        .w_full()
        .h(px(height))
        .child(
            div()
                .id(list.id.clone())
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&list.scroll)
                .child(rows),
        )
        .child(dates(&list, height, at, &view.p))
        .into_any_element()
}

pub(super) fn visit_list(
    view: &TimelineView,
    model: Rc<Timeline>,
    slice: Rc<TimelineSlice>,
    index: usize,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let lane = &slice.lanes[index];
    let count = model.visit_count(lane);
    let id = SharedString::from(format!("history-timeline-details:{}:{}", view.tab, lane.id));
    let scroll = owned_scroll_handle(id.clone(), view.window.as_str());
    dated_rows(
        view,
        DatedRows {
            id,
            count,
            max_rows: 5,
            scroll,
        },
        |i| model.visit(lane, i).at,
        |i, window, cx| detail_visit(view, model.visit(lane, i), i, window, cx),
        window,
        cx,
    )
}
