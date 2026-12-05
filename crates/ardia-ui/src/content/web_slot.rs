use crate::scale::px;
use ardia_state::omnibox::url::display_url;
use ardia_state::tabs::Tab;
use gpui::{
    AnyElement, FontWeight, IntoElement, NativeView, ParentElement, SharedString, Styled, div,
    prelude::*, relative,
};

use crate::look::Palette;
use crate::primitives::controls::spinner;
use crate::primitives::favicon::render_favicon;
use crate::window::chrome::{Chrome, tab_title};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SlotCorners {
    pub top: f32,
    pub bottom: f32,
}

impl SlotCorners {
    pub fn native(&self) -> gpui::Corners<gpui::Pixels> {
        gpui::Corners {
            top_left: px(self.top),
            top_right: px(self.top),
            bottom_right: px(self.bottom),
            bottom_left: px(self.bottom),
        }
    }
}

pub(crate) fn backdrop_corner_cutout(corners: gpui::Corners<gpui::Pixels>) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| window.expose_backdrop_corners(bounds, corners),
    )
    .absolute()
    .inset_0()
}

pub fn placeholder(c: &Chrome, tab: &Tab, corners: SlotCorners) -> AnyElement {
    let p: &Palette = c.p;
    let url = SharedString::from(display_url(&tab.url));
    let loading = tab.live.loading;
    div()
        .id(SharedString::from(format!("web-placeholder:{}", tab.id)))
        .debug_selector(|| "web-placeholder".into())
        .size_full()
        .relative()
        .rounded_t(px(corners.top))
        .rounded_b(px(corners.bottom))
        .bg(p.card)
        .overflow_hidden()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.))
        .when(loading, |this| {
            this.child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .h(px(2.))
                    .w(relative(tab.live.progress.clamp(0.05, 1.0)))
                    .bg(p.accent),
            )
        })
        .child(render_favicon(&c.favicon(tab), 32., p))
        .child(
            div()
                .max_w(px(520.))
                .px(px(24.))
                .text_size(px(crate::primitives::tokens::type_size::title()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text)
                .truncate()
                .child(tab_title(tab)),
        )
        .child(
            div()
                .max_w(px(520.))
                .px(px(24.))
                .text_size(px(crate::primitives::tokens::type_size::small()))
                .text_color(p.text_tertiary)
                .truncate()
                .child(url),
        )
        .when(loading, |this| this.child(spinner(14., p.text_secondary)))
        .into_any_element()
}

pub fn docked_corners(
    shape: gpui::Corners<gpui::Pixels>,
    rect: ardia_engine::Rect,
    container: [f32; 2],
) -> gpui::Corners<gpui::Pixels> {
    let zero = gpui::px(0.0);
    let width = f64::from(container[0].max(0.0).trunc());
    let height = f64::from(container[1].max(0.0).trunc());
    let left = rect.x <= 0.5;
    let top = rect.y <= 0.5;
    let right = rect.x + rect.width >= width - 0.5;
    let bottom = rect.y + rect.height >= height - 0.5;
    gpui::Corners {
        top_left: if left && top { shape.top_left } else { zero },
        top_right: if right && top { shape.top_right } else { zero },
        bottom_right: if right && bottom {
            shape.bottom_right
        } else {
            zero
        },
        bottom_left: if left && bottom {
            shape.bottom_left
        } else {
            zero
        },
    }
}

pub const DOCKED_DEVTOOLS_SHARE: f32 = 0.38;

pub fn page_area(
    size: (f32, f32),
    layout: Option<ardia_engine::DevToolsLayout>,
) -> (f32, f32, f32, f32) {
    match layout.filter(|layout| layout.devtools.width > 0.0 && layout.devtools.height > 0.0) {
        Some(layout) => (
            layout.page.x as f32,
            layout.page.y as f32,
            layout.page.width as f32,
            layout.page.height as f32,
        ),
        None => (0.0, 0.0, size.0 * (1.0 - DOCKED_DEVTOOLS_SHARE), size.1),
    }
}

pub fn web_slot(
    c: &Chrome,
    tab: &Tab,
    page: Option<NativeView>,
    devtools: Option<NativeView>,
    devtools_layout: Option<ardia_engine::DevToolsLayout>,
    corners: SlotCorners,
) -> AnyElement {
    if let Some(internal) = crate::pages::InternalPage::of(&tab.url)
        .and_then(|internal| crate::pages::internal_page(c, tab, &internal, corners))
    {
        return div()
            .size_full()
            .relative()
            .rounded_t(px(corners.top))
            .rounded_b(px(corners.bottom))
            .overflow_hidden()
            .child(internal)
            .when(corners.top > 0. || corners.bottom > 0., |slot| {
                slot.child(backdrop_corner_cutout(corners.native()))
            })
            .into_any_element();
    }
    let Some(page) = page else {
        return placeholder(c, tab, corners);
    };
    if let (Some(devtools), Some(layout)) = (&devtools, devtools_layout)
        && layout.devtools.width > 0.0
        && layout.devtools.height > 0.0
    {
        let dt = layout.devtools;
        let pg = layout.page;
        return div()
            .size_full()
            .relative()
            .rounded_t(px(corners.top))
            .rounded_b(px(corners.bottom))
            .overflow_hidden()
            .child(
                div()
                    .id(SharedString::from(format!("devtools-pane:{}", tab.id)))
                    .debug_selector(|| "devtools-pane".into())
                    .absolute()
                    .left(gpui::px(dt.x as f32))
                    .top(gpui::px(dt.y as f32))
                    .w(gpui::px(dt.width as f32))
                    .h(gpui::px(dt.height as f32))
                    .child(devtools.clone()),
            )
            .child(
                div()
                    .id(SharedString::from(format!("page-pane:{}", tab.id)))
                    .debug_selector(|| "page-pane".into())
                    .absolute()
                    .left(gpui::px(pg.x as f32))
                    .top(gpui::px(pg.y as f32))
                    .w(gpui::px(pg.width as f32))
                    .h(gpui::px(pg.height as f32))
                    .child(page),
            )
            .into_any_element();
    }
    div()
        .size_full()
        .flex()
        .rounded_t(px(corners.top))
        .rounded_b(px(corners.bottom))
        .overflow_hidden()
        .child(div().flex_1().min_w_0().h_full().child(page))
        .when_some(devtools, |this, devtools| {
            this.child(
                div()
                    .flex_none()
                    .w(relative(DOCKED_DEVTOOLS_SHARE))
                    .h_full()
                    .border_l(px(1.))
                    .border_color(c.p.divider)
                    .child(devtools),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docked_corners_round_only_outer_edges() {
        let shape = gpui::Corners {
            top_left: gpui::px(10.0),
            top_right: gpui::px(10.0),
            bottom_right: gpui::px(12.0),
            bottom_left: gpui::px(12.0),
        };
        let z = gpui::px(0.0);
        let bottom_page = docked_corners(
            shape,
            ardia_engine::Rect {
                x: 0.0,
                y: 0.0,
                width: 1000.0,
                height: 400.0,
            },
            [1000.0, 700.0],
        );
        assert_eq!(bottom_page.top_left, gpui::px(10.0));
        assert_eq!(bottom_page.top_right, gpui::px(10.0));
        assert_eq!(bottom_page.bottom_left, z);
        assert_eq!(bottom_page.bottom_right, z);

        let left_page = docked_corners(
            shape,
            ardia_engine::Rect {
                x: 320.0,
                y: 0.0,
                width: 680.0,
                height: 700.0,
            },
            [1000.0, 700.0],
        );
        assert_eq!(left_page.top_left, z);
        assert_eq!(left_page.bottom_left, z);
        assert_eq!(left_page.top_right, gpui::px(10.0));
        assert_eq!(left_page.bottom_right, gpui::px(12.0));

        let right_page = docked_corners(
            shape,
            ardia_engine::Rect {
                x: 0.0,
                y: 0.0,
                width: 680.0,
                height: 700.0,
            },
            [1000.0, 700.0],
        );
        assert_eq!(right_page.top_left, gpui::px(10.0));
        assert_eq!(right_page.bottom_left, gpui::px(12.0));
        assert_eq!(right_page.top_right, z);
        assert_eq!(right_page.bottom_right, z);

        let scaled_bottom_devtools = docked_corners(
            shape,
            ardia_engine::Rect {
                x: 0.0,
                y: 400.0,
                width: 1000.0,
                height: 300.0,
            },
            [1000.9, 700.9],
        );
        assert_eq!(scaled_bottom_devtools.top_left, z);
        assert_eq!(scaled_bottom_devtools.top_right, z);
        assert_eq!(scaled_bottom_devtools.bottom_left, gpui::px(12.0));
        assert_eq!(scaled_bottom_devtools.bottom_right, gpui::px(12.0));
    }
}
