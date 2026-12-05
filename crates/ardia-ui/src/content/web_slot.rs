use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use crate::scale::px;
use ardia_engine::{PageHole, Rect};
use ardia_state::omnibox::url::display_url;
use ardia_state::tabs::Tab;
use ardia_state::{TabId, WindowId};
use gpui::{
    AnyElement, App, Bounds, FontWeight, IntoElement, NativeView, ParentElement, Pixels,
    SharedString, Styled, Window, canvas, div, prelude::*, relative,
};

use crate::look::Palette;
use crate::primitives::controls::spinner;
use crate::primitives::favicon::render_favicon;
use crate::window::chrome::{Chrome, tab_title};

#[derive(Default)]
struct Measured {
    frames: Vec<(TabId, Rect)>,
    holes: Vec<(usize, PageHole)>,
}

type Shared = Rc<RefCell<Measured>>;

thread_local! {
    static OPEN_SLOTS: RefCell<HashMap<gpui::WindowId, Shared>> = RefCell::new(HashMap::new());
}

#[derive(Clone, Default)]
pub(crate) struct PageSlots(Shared);

impl PageSlots {
    pub(crate) fn collect(
        host: &Arc<dyn crate::UiHost>,
        id: &WindowId,
        window: &Window,
        cx: &mut App,
    ) -> Option<Self> {
        if !host.tracks_page_slots() {
            return None;
        }
        let slots = Self::default();
        let taken = slots.clone();
        let window_id = window.window_handle().window_id();
        OPEN_SLOTS.with_borrow_mut(|open| open.insert(window_id, Rc::clone(&slots.0)));
        let host = Arc::clone(host);
        let id = id.clone();
        window.defer(cx, move |_, _| {
            OPEN_SLOTS.with_borrow_mut(|open| {
                if open
                    .get(&window_id)
                    .is_some_and(|open| Rc::ptr_eq(open, &taken.0))
                {
                    open.remove(&window_id);
                }
            });
            let measured = taken.0.take();
            let holes = holes_by_tab(&measured.frames, &measured.holes);
            host.page_slots(id, measured.frames, holes);
        });
        Some(slots)
    }

    pub(crate) fn measure(&self, tab: &TabId) -> impl IntoElement {
        let measured = Rc::clone(&self.0);
        let tab = tab.clone();
        canvas(
            move |bounds, window, _| {
                let bounds = bounds.intersect(&window.content_mask().bounds);
                if let Some(frame) = device_frame(bounds, window.scale_factor()) {
                    measured.borrow_mut().frames.push((tab, frame));
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0()
    }
}

fn holes_by_tab(frames: &[(TabId, Rect)], holes: &[(usize, PageHole)]) -> Vec<(TabId, PageHole)> {
    holes
        .iter()
        .flat_map(|(below, hole)| {
            frames
                .iter()
                .take(*below)
                .map(move |(tab, _)| (tab.clone(), *hole))
        })
        .collect()
}

pub fn page_cover() -> impl IntoElement {
    page_hole(0.0)
}

fn push_hole(measured: &Shared, hole: PageHole) {
    let mut measured = measured.borrow_mut();
    let below = measured.frames.len();
    measured.holes.push((below, hole));
}

fn record_hole(
    window_id: gpui::WindowId,
    measured: &Shared,
    hole: PageHole,
    pane: Option<gpui::EntityId>,
    parts: &[gpui::EntityId],
) {
    push_hole(measured, hole);
    crate::window::panes::note_hole_in(pane);
    crate::window::parts::note_hole_in(parts);
    crate::window::parts::on_reuse(|| {
        Rc::new(move |_: &mut gpui::Window, _: &mut gpui::App| {
            if let Some(measured) = OPEN_SLOTS.with_borrow(|open| open.get(&window_id).cloned()) {
                push_hole(&measured, hole);
            }
        })
    });
}

pub fn page_hole(radius: f32) -> impl IntoElement {
    let pane = crate::window::panes::drawing_pane();
    let parts = crate::window::parts::enclosing_parts();
    canvas(
        move |bounds, window, _| {
            let window_id = window.window_handle().window_id();
            let Some(measured) = OPEN_SLOTS.with_borrow(|open| open.get(&window_id).cloned())
            else {
                return;
            };
            if !has_area(bounds) {
                return;
            }
            let drawn = window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal);
            let bounds = drawn.bounds.intersect(&drawn.content_mask.bounds);
            let scale = window.scale_factor();
            if let Some(frame) = covering_frame(bounds, scale) {
                let hole = PageHole::new(
                    frame,
                    hole_radius(radius, crate::scale::current(), window.paint_scale(), scale),
                );
                record_hole(window_id, &measured, hole, pane, &parts);
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .inset_0()
}

fn has_area(bounds: Bounds<Pixels>) -> bool {
    f32::from(bounds.size.width) > 0.0 && f32::from(bounds.size.height) > 0.0
}

fn hole_radius(points: f32, ui_scale: f32, paint_scale: f32, device_scale: f32) -> f64 {
    let radius = points * ui_scale * paint_scale * device_scale;
    if radius.is_finite() {
        f64::from(radius.max(0.0))
    } else {
        0.0
    }
}

fn covering_frame(bounds: Bounds<Pixels>, scale: f32) -> Option<Rect> {
    let edges = [
        f32::from(bounds.left()) * scale,
        f32::from(bounds.top()) * scale,
        f32::from(bounds.right()) * scale,
        f32::from(bounds.bottom()) * scale,
    ];
    if !edges.iter().all(|edge| edge.is_finite()) || edges[2] <= edges[0] || edges[3] <= edges[1] {
        return None;
    }
    let left = f64::from(edges[0].floor());
    let top = f64::from(edges[1].floor());
    let frame = Rect::new(
        left,
        top,
        f64::from(edges[2].ceil()) - left,
        f64::from(edges[3].ceil()) - top,
    );
    (frame.is_valid() && frame.width > 0.0 && frame.height > 0.0).then_some(frame)
}

fn device_frame(bounds: Bounds<Pixels>, scale: f32) -> Option<Rect> {
    let snap = |edge: Pixels| {
        let scaled = f32::from(edge) * scale;
        f64::from((scaled.abs() - 0.5).ceil().copysign(scaled))
    };
    let left = snap(bounds.left());
    let top = snap(bounds.top());
    let frame = Rect::new(
        left,
        top,
        snap(bounds.right()) - left,
        snap(bounds.bottom()) - top,
    );
    (frame.is_valid() && frame.width > 0.0 && frame.height > 0.0).then_some(frame)
}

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

fn internal_slot(c: &Chrome, tab: &Tab, slot: crate::pages::InternalSlot) -> Option<AnyElement> {
    let page = crate::pages::InternalPage::of(&tab.url)?;
    let internal = crate::pages::internal_page(c, tab, &page, slot)?;
    let corners = slot.corners;
    Some(
        div()
            .size_full()
            .relative()
            .rounded_t(px(corners.top))
            .rounded_b(px(corners.bottom))
            .overflow_hidden()
            .child(internal)
            .when(corners.top > 0. || corners.bottom > 0., |slot| {
                slot.child(backdrop_corner_cutout(corners.native()))
            })
            .into_any_element(),
    )
}

pub(crate) fn web_slot(
    c: &Chrome,
    tab: &Tab,
    page: Option<NativeView>,
    devtools: Option<NativeView>,
    devtools_layout: Option<ardia_engine::DevToolsLayout>,
    slot: crate::pages::InternalSlot,
    slots: Option<&PageSlots>,
) -> AnyElement {
    if let Some(internal) = internal_slot(c, tab, slot) {
        return internal;
    }
    let corners = slot.corners;
    let Some(page) = page else {
        let page = placeholder(c, tab, corners);
        return if let Some(slots) = slots {
            div()
                .size_full()
                .relative()
                .child(page)
                .child(slots.measure(&tab.id))
                .into_any_element()
        } else {
            page
        };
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
                    .when_some(slots, |pane, slots| pane.child(slots.measure(&tab.id)))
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
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .relative()
                .when_some(slots, |pane, slots| pane.child(slots.measure(&tab.id)))
                .child(page),
        )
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
    fn page_slots_snap_both_edges_at_fractional_dpi() {
        let bounds = Bounds::from_corners(
            gpui::point(gpui::px(1.0), gpui::px(17.0)),
            gpui::point(gpui::px(101.5), gpui::px(250.0)),
        );
        assert_eq!(
            device_frame(bounds, 1.0),
            Some(Rect::new(1.0, 17.0, 100.0, 233.0))
        );
        assert_eq!(
            device_frame(bounds, 1.5),
            Some(Rect::new(1.0, 25.0, 151.0, 350.0))
        );
        assert_eq!(device_frame(bounds, f32::NAN), None);
    }

    #[gpui::test]
    fn desktop_page_slots_follow_sidebar_resize_split_and_visibility(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::tests::support::Browser;
        use ardia_state::Action;
        use ardia_state::model::{Orientation, TabLayout};
        let browser = Browser::open_with(cx, |host| host.enable_page_slots());
        let size = |cx: &gpui::TestAppContext, width, height| {
            gpui::VisualTestContext::from_window(browser.handle.into(), cx)
                .simulate_resize(gpui::size(gpui::px(width), gpui::px(height)));
        };
        let frames = |cx: &mut gpui::TestAppContext| {
            browser.redraw(cx);
            browser.host.measured_page_slots()
        };
        size(cx, 1150.0, 820.0);
        let visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
        visual.simulate_scale_factor_change(1.0);
        let first = browser.active();
        let open = frames(cx);
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].0, first);
        visual.simulate_scale_factor_change(2.0);
        let scaled = frames(cx);
        assert_eq!(scaled.len(), 1);
        assert_eq!(scaled[0].0, first);
        assert!((scaled[0].1.width - 2.0 * open[0].1.width).abs() <= 2.0);
        assert!((scaled[0].1.height - 2.0 * open[0].1.height).abs() <= 2.0);
        visual.simulate_scale_factor_change(1.0);
        browser.act(
            cx,
            Action::ToggleSidebar {
                window: browser.window.clone(),
            },
        );
        browser
            .handle
            .update(cx, |view, _, _| view.dock.snap(0.0))
            .unwrap();
        let closed = frames(cx);
        assert!(closed[0].1.width > open[0].1.width);
        browser.act(
            cx,
            Action::UpdateSettings {
                patch: ardia_state::settings::SettingsPatch::new().set("autoHideTabs", true),
                from_sync: false,
            },
        );
        let auto_hidden = frames(cx);
        browser.act(
            cx,
            Action::SetSidebarPeeking {
                window: browser.window.clone(),
                peeking: true,
            },
        );
        assert_eq!(frames(cx), auto_hidden);
        size(cx, 980.0, 730.0);
        let resized = frames(cx);
        assert!(resized[0].1.width < auto_hidden[0].1.width);
        assert!(resized[0].1.height < auto_hidden[0].1.height);
        browser.act(
            cx,
            Action::ToggleSidebar {
                window: browser.window.clone(),
            },
        );
        browser.act(
            cx,
            Action::SetTabLayout {
                window: Some(browser.window.clone()),
                layout: TabLayout::Top,
            },
        );
        let top = frames(cx);
        assert_ne!(top, resized);
        let second = browser.new_tab(cx, "https://second.example/");
        assert_eq!(
            frames(cx)
                .iter()
                .map(|(id, _)| id.clone())
                .collect::<Vec<_>>(),
            vec![second.clone()]
        );
        browser.act(
            cx,
            Action::SplitTabs {
                tabs: vec![first.clone(), second.clone()],
                orientation: Orientation::Horizontal,
            },
        );
        let horizontal = frames(cx);
        assert_eq!(horizontal.len(), 2);
        assert_ne!(horizontal[0].1.x, horizontal[1].1.x);
        browser.act(
            cx,
            Action::RemoveFromSplit {
                tab: second.clone(),
            },
        );
        browser.act(
            cx,
            Action::SplitTabs {
                tabs: vec![first, second],
                orientation: Orientation::Vertical,
            },
        );
        let vertical = frames(cx);
        assert_eq!(vertical.len(), 2);
        assert_ne!(vertical[0].1.y, vertical[1].1.y);
    }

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

    #[test]
    fn page_holes_cover_every_device_pixel_an_overlay_touches() {
        let bounds = Bounds::from_corners(
            gpui::point(gpui::px(10.4), gpui::px(20.6)),
            gpui::point(gpui::px(110.2), gpui::px(80.1)),
        );
        assert_eq!(
            covering_frame(bounds, 1.0),
            Some(Rect::new(10.0, 20.0, 101.0, 61.0))
        );
        assert_eq!(
            covering_frame(bounds, 1.5),
            Some(Rect::new(15.0, 30.0, 151.0, 91.0))
        );
        let empty = Bounds::from_corners(
            gpui::point(gpui::px(10.0), gpui::px(20.0)),
            gpui::point(gpui::px(10.0), gpui::px(80.0)),
        );
        assert_eq!(covering_frame(empty, 1.0), None);
        let fractional_width = Bounds::from_corners(
            gpui::point(gpui::px(10.4), gpui::px(20.0)),
            gpui::point(gpui::px(10.4), gpui::px(80.0)),
        );
        assert_eq!(covering_frame(fractional_width, 1.0), None);
        let fractional_height = Bounds::from_corners(
            gpui::point(gpui::px(10.0), gpui::px(20.6)),
            gpui::point(gpui::px(90.0), gpui::px(20.6)),
        );
        assert_eq!(covering_frame(fractional_height, 1.5), None);
        assert!(!has_area(fractional_width));
        assert_eq!(covering_frame(bounds, f32::NAN), None);
    }

    #[test]
    fn a_hole_cuts_only_the_pages_drawn_beneath_it() {
        let main = TabId::new("main");
        let peek = TabId::new("peek");
        let frames = [
            (main.clone(), Rect::new(0.0, 0.0, 800.0, 600.0)),
            (peek.clone(), Rect::new(100.0, 80.0, 600.0, 440.0)),
        ];
        let scrim = PageHole::new(Rect::new(0.0, 0.0, 800.0, 600.0), 12.0);
        let menu = PageHole::new(Rect::new(300.0, 200.0, 200.0, 300.0), 10.0);
        assert_eq!(
            holes_by_tab(&frames, &[(1, scrim), (2, menu)]),
            vec![(main.clone(), scrim), (main, menu), (peek, menu)]
        );
        assert!(holes_by_tab(&frames, &[(0, menu)]).is_empty());
    }

    struct ScaledHoleProbe {
        host: Arc<dyn crate::UiHost>,
    }

    impl gpui::Render for ScaledHoleProbe {
        fn render(
            &mut self,
            window: &mut Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            let slots = PageSlots::collect(&self.host, &WindowId::new("probe"), window, cx)
                .expect("the mock host tracks page slots");
            div()
                .size_full()
                .relative()
                .child(slots.measure(&TabId::new("page")))
                .child(
                    div()
                        .id("scaled-ancestor")
                        .absolute()
                        .left_0()
                        .top_0()
                        .w(gpui::px(800.0))
                        .h(gpui::px(600.0))
                        .scale(0.5)
                        .child(
                            div()
                                .absolute()
                                .left(gpui::px(100.0))
                                .top(gpui::px(100.0))
                                .w(gpui::px(200.0))
                                .h(gpui::px(100.0))
                                .child(page_hole(0.0)),
                        ),
                )
        }
    }

    #[gpui::test]
    fn a_hole_follows_a_scaled_ancestor_to_where_its_surface_is_drawn(
        cx: &mut gpui::TestAppContext,
    ) {
        let mock = crate::mock::MockUiHost::new(Arc::new(ardia_state::BrowserStore::in_memory(
            ardia_state::BrowserState::default(),
            ardia_state::IdGen::with_launch("hole-probe"),
        )));
        mock.enable_page_slots();
        let host: Arc<dyn crate::UiHost> = mock.clone();
        let window = cx.add_window(|_, _| ScaledHoleProbe { host });
        let visual = gpui::VisualTestContext::from_window(window.into(), cx);
        visual.simulate_resize(gpui::size(gpui::px(800.0), gpui::px(600.0)));
        visual.simulate_scale_factor_change(1.0);
        window
            .update(cx, |_, window, cx| {
                window.refresh();
                cx.notify();
            })
            .expect("the probe is open");
        cx.run_until_parked();
        let holes = mock.measured_page_holes();
        assert_eq!(
            holes.iter().map(|hole| hole.frame).collect::<Vec<_>>(),
            vec![Rect::new(250.0, 200.0, 100.0, 50.0)],
            "a panel at (100, 100, 200 × 100) under a half-scale ancestor about (400, 300) draws at (250, 200, 100 × 50)"
        );
    }

    #[test]
    fn hole_corners_follow_the_ui_scale_the_paint_scale_and_the_display() {
        assert_eq!(hole_radius(12.0, 1.0, 1.0, 1.0), 12.0);
        assert_eq!(hole_radius(12.0, 1.25, 1.0, 2.0), 30.0);
        assert_eq!(hole_radius(12.0, 0.875, 1.0, 1.0), 10.5);
        assert_eq!(hole_radius(12.0, 1.0, 0.5, 2.0), 12.0);
        assert_eq!(hole_radius(-3.0, 1.0, 1.0, 1.0), 0.0);
        assert_eq!(hole_radius(12.0, f32::NAN, 1.0, 1.0), 0.0);
    }

    #[gpui::test]
    fn desktop_menus_and_the_command_bar_cut_holes_where_they_draw_over_the_page(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::msg::{MenuTarget, Msg};
        use crate::tests::support::Browser;
        let browser = Browser::open_with(cx, |host| host.enable_page_slots());
        let visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
        visual.simulate_resize(gpui::size(gpui::px(1150.0), gpui::px(820.0)));
        visual.simulate_scale_factor_change(1.0);
        let holes = |cx: &mut gpui::TestAppContext| {
            browser.redraw(cx);
            cx.run_until_parked();
            browser.host.measured_page_holes()
        };
        let send = |cx: &mut gpui::TestAppContext, msg: Msg| {
            browser
                .handle
                .update(cx, |view, window, cx| view.handle(msg, window, cx))
                .expect("the window is open");
        };
        assert!(holes(cx).is_empty(), "nothing is drawn over the page");
        let page = browser.host.measured_page_slots()[0].1;
        let at = gpui::point(
            gpui::px((page.x + 120.0) as f32),
            gpui::px((page.y + 120.0) as f32),
        );
        send(cx, Msg::Menu(Some((MenuTarget::SidebarOverflow, at))));
        let menu = holes(cx);
        let inside = |hole: &PageHole, x: f64, y: f64| {
            hole.frame.x <= x
                && hole.frame.y <= y
                && x < hole.frame.x + hole.frame.width
                && y < hole.frame.y + hole.frame.height
        };
        let probe = (page.x + 130.0, page.y + 130.0);
        assert!(
            menu.iter()
                .any(|hole| inside(hole, probe.0, probe.1) && hole.radius > 0.0),
            "the menu at {at:?} leaves no hole in the page: {menu:?}"
        );
        assert!(
            menu.iter()
                .all(|hole| hole.frame.width < page.width && hole.frame.height < page.height),
            "a menu cuts only itself out of the page: {menu:?}"
        );
        send(cx, Msg::CloseOverlays);
        assert!(holes(cx).is_empty(), "a closed menu gives the page back");
        browser.keys(cx, "cmd-l");
        let bar = holes(cx);
        assert!(
            !bar.is_empty(),
            "the command bar over the page leaves no hole in it"
        );
        assert!(
            bar.iter().any(|hole| hole.frame.width >= 300.0),
            "the command bar's hole is too small: {bar:?}"
        );
    }

    fn slotted_browser(cx: &mut gpui::TestAppContext) -> crate::tests::support::Browser {
        let browser =
            crate::tests::support::Browser::open_with(cx, |host| host.enable_page_slots());
        let visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
        visual.simulate_resize(gpui::size(gpui::px(1150.0), gpui::px(820.0)));
        visual.simulate_scale_factor_change(1.0);
        browser.redraw(cx);
        cx.run_until_parked();
        browser
    }

    #[gpui::test]
    fn a_press_in_the_page_closes_an_open_menu_as_the_click_catcher_would(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::msg::{MenuTarget, Msg};
        let browser = slotted_browser(cx);
        let tab = browser.active();
        browser
            .handle
            .update(cx, |view, window, cx| {
                view.handle(
                    Msg::Menu(Some((
                        MenuTarget::SidebarOverflow,
                        gpui::point(gpui::px(400.0), gpui::px(200.0)),
                    ))),
                    window,
                    cx,
                )
            })
            .expect("the window is open");
        browser.redraw(cx);
        cx.run_until_parked();
        assert!(browser.view(cx, |view| view.ui.menu.is_some()));
        assert!(
            browser.host.page_is_inert(&browser.window),
            "an open menu holds presses away from the page"
        );
        browser.host.press_page(&browser.window);
        cx.run_until_parked();
        assert!(
            browser.view(cx, |view| view.ui.menu.is_none()),
            "a press in the page closes the menu"
        );
        browser.redraw(cx);
        cx.run_until_parked();
        assert!(
            !browser.host.page_is_inert(&browser.window),
            "the page takes presses again once the menu is gone"
        );
        browser.redraw(cx);
        cx.run_until_parked();
        browser.host.press_page(&browser.window);
        cx.run_until_parked();
        assert_eq!(
            browser.active(),
            tab,
            "a press with nothing open changes nothing"
        );
    }

    #[gpui::test]
    fn a_hole_drawn_in_a_cached_part_is_measured_again_when_the_part_is_reused(
        cx: &mut gpui::TestAppContext,
    ) {
        let visual = cx.add_empty_window();
        visual.update(|window, cx| {
            let window_id = window.window_handle().window_id();
            let measured: Shared = Rc::new(RefCell::new(Measured::default()));
            OPEN_SLOTS.with_borrow_mut(|open| open.insert(window_id, Rc::clone(&measured)));
            let hole = PageHole::new(Rect::new(10.0, 20.0, 30.0, 40.0), 4.0);
            let hooks = crate::window::parts::collecting_reuse_hooks(|| {
                record_hole(window_id, &measured, hole, None, &[])
            });
            assert_eq!(measured.borrow().holes, vec![(0, hole)]);
            assert_eq!(
                hooks.len(),
                1,
                "the hole leaves a hook for when its part is reused"
            );
            measured.borrow_mut().holes.clear();
            for hook in &hooks {
                hook(window, cx);
            }
            assert_eq!(
                measured.borrow().holes,
                vec![(0, hole)],
                "reusing the cached part measures its hole again"
            );
            OPEN_SLOTS.with_borrow_mut(|open| open.remove(&window_id));
        });
    }

    #[derive(Clone, PartialEq)]
    struct CardSpec;

    struct PanedHoleProbe {
        host: Arc<dyn crate::UiHost>,
        state: Arc<ardia_state::BrowserState>,
        browser: Arc<ardia_state::windows::BrowserWindow>,
        look: crate::look::Look,
        layout: crate::window::layout::ChromeLayout,
        ui: crate::window::chrome::ChromeUi,
        sections: Rc<crate::sidebar::model::Sections>,
        rename: gpui::Entity<crate::primitives::text_input::TextInput>,
        emit: crate::msg::Emit,
        pane: crate::window::panes::PaneSlot<CardSpec>,
    }

    impl PanedHoleProbe {
        fn ignore(&mut self, _: crate::msg::Msg, _: &mut Window, _: &mut gpui::Context<Self>) {}
    }

    fn card_in_a_part(
        c: &crate::window::chrome::Chrome,
        _: &CardSpec,
        _: &mut Window,
        _: &mut gpui::App,
    ) -> gpui::AnyElement {
        crate::window::parts::sidebar_part(c, "probe-card", 0, false, |_| {
            gpui::deferred(
                div()
                    .absolute()
                    .left(gpui::px(100.0))
                    .top(gpui::px(100.0))
                    .w(gpui::px(200.0))
                    .h(gpui::px(100.0))
                    .child(page_hole(0.0)),
            )
            .into_any_element()
        })
    }

    impl gpui::Render for PanedHoleProbe {
        fn render(
            &mut self,
            window: &mut Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            let slots = PageSlots::collect(&self.host, &WindowId::new("probe"), window, cx)
                .expect("the mock host tracks page slots");
            let chrome = crate::window::chrome::Chrome {
                state: &self.state,
                window: &self.browser,
                look: &self.look,
                p: &self.look.p,
                layout: &self.layout,
                emit: &self.emit,
                host: &self.host,
                ui: &self.ui,
                active: None,
                rename_input: &self.rename,
                sections: &self.sections,
                toast_focus: None,
            };
            let source = crate::window::panes::ChromeSource {
                state: &self.state,
                window: &self.browser,
                sections: &self.sections,
                chrome: &chrome,
            };
            let pane = self.pane.place(&source, &CardSpec, cx);
            div()
                .size_full()
                .relative()
                .child(slots.measure(&TabId::new("page")))
                .child(pane)
        }
    }

    #[gpui::test]
    fn a_deferred_hole_in_a_cached_pane_and_part_is_still_cut_on_the_next_frame(
        cx: &mut gpui::TestAppContext,
    ) {
        let browser =
            crate::tests::support::Browser::open_with(cx, |host| host.enable_page_slots());
        let layout = browser
            .handle
            .read_with(cx, |view, _| {
                *view.layout.as_ref().expect("a laid out window")
            })
            .expect("the window is open");
        let state = browser.state();
        let shown = state
            .window(browser.window.as_str())
            .cloned()
            .expect("the browser window");
        let mock = crate::mock::MockUiHost::new(Arc::new(ardia_state::BrowserStore::in_memory(
            ardia_state::BrowserState::default(),
            ardia_state::IdGen::with_launch("paned-hole"),
        )));
        mock.enable_page_slots();
        let host: Arc<dyn crate::UiHost> = mock.clone();
        let probe = cx.add_window(|_, cx| PanedHoleProbe {
            look: crate::look::Look::new(
                &state,
                browser.window.as_str(),
                gpui::WindowAppearance::Light,
            ),
            host,
            state: Arc::clone(&state),
            browser: shown,
            layout,
            ui: crate::window::chrome::ChromeUi::default(),
            sections: Rc::new(crate::sidebar::model::Sections::default()),
            rename: cx.new(|cx| crate::primitives::text_input::TextInput::new("Name", cx)),
            emit: crate::msg::Emit::new(cx.weak_entity(), PanedHoleProbe::ignore),
            pane: crate::window::panes::PaneSlot::new(card_in_a_part, cx),
        });
        let visual = gpui::VisualTestContext::from_window(probe.into(), cx);
        visual.simulate_resize(gpui::size(gpui::px(800.0), gpui::px(600.0)));
        visual.simulate_scale_factor_change(1.0);
        probe
            .update(cx, |_, window, cx| {
                window.refresh();
                cx.notify();
            })
            .expect("the probe is open");
        cx.run_until_parked();
        let cut = |mock: &crate::mock::MockUiHost| {
            mock.measured_page_holes_for(&TabId::new("page"))
                .iter()
                .any(|hole| hole.frame.width >= 200.0 && hole.frame.height >= 100.0)
        };
        assert!(cut(&mock), "the deferred card in the part cuts its hole");
        for frame in 2..=3 {
            probe
                .update(cx, |_, _, cx| cx.notify())
                .expect("the probe is open");
            cx.run_until_parked();
            assert!(
                cut(&mock),
                "frame {frame}: the pane and part are drawn fresh rather than from their caches, so the hole is still cut"
            );
        }
    }

    #[gpui::test]
    fn a_press_in_the_page_closes_downloads_without_reaching_the_page(
        cx: &mut gpui::TestAppContext,
    ) {
        use ardia_state::windows::Popover;
        let browser = slotted_browser(cx);
        browser.act(
            cx,
            ardia_state::Action::SetPopover {
                window: browser.window.clone(),
                popover: Some(Popover::Downloads),
            },
        );
        browser.redraw(cx);
        cx.run_until_parked();
        assert!(
            browser.host.page_is_inert(&browser.window),
            "open Downloads holds presses away from the page"
        );
        browser.host.press_page(&browser.window);
        cx.run_until_parked();
        browser.redraw(cx);
        cx.run_until_parked();
        assert_eq!(
            browser
                .state()
                .window(browser.window.as_str())
                .and_then(|window| window.chrome.popover.clone()),
            None,
            "a press in the page closes Downloads"
        );
        assert!(
            !browser.host.page_is_inert(&browser.window),
            "the page takes presses again once Downloads is gone"
        );
    }

    #[gpui::test]
    fn a_modal_sheet_covers_the_whole_page_so_the_page_cannot_be_pressed(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::msg::Msg;
        let browser = slotted_browser(cx);
        let page = browser.host.measured_page_slots()[0].1;
        browser
            .handle
            .update(cx, |view, window, cx| {
                view.handle(
                    Msg::People(crate::profiles::layer::PeopleMsg::CreateProfile),
                    window,
                    cx,
                )
            })
            .expect("the window is open");
        browser.redraw(cx);
        cx.run_until_parked();
        let holes = browser.host.measured_page_holes();
        assert!(
            holes.iter().any(|hole| {
                hole.frame.x <= page.x
                    && hole.frame.y <= page.y
                    && hole.frame.x + hole.frame.width >= page.x + page.width
                    && hole.frame.y + hole.frame.height >= page.y + page.height
            }),
            "the sheet's scrim covers {page:?}: {holes:?}"
        );
    }

    #[gpui::test]
    fn the_find_bar_cuts_its_hole_in_the_page_it_searches(cx: &mut gpui::TestAppContext) {
        let browser = slotted_browser(cx);
        let (tab, page) = browser.host.measured_page_slots()[0].clone();
        assert!(browser.host.measured_page_holes_for(&tab).is_empty());
        browser.keys(cx, "cmd-f");
        browser.redraw(cx);
        cx.run_until_parked();
        let holes = browser.host.measured_page_holes_for(&tab);
        assert!(
            holes.iter().any(|hole| {
                hole.frame.x > page.x + page.width / 2.0
                    && hole.frame.y >= page.y
                    && hole.frame.y < page.y + page.height / 3.0
                    && hole.radius > 0.0
            }),
            "the find bar at the page's top right leaves no hole: {holes:?}"
        );
    }

    #[gpui::test]
    fn search_tabs_and_the_icon_picker_close_like_any_other_overlay(cx: &mut gpui::TestAppContext) {
        use crate::msg::Msg;
        let browser = slotted_browser(cx);
        let tab = browser.active();
        browser.new_tab(cx, "https://second.example/");
        let key = browser.window.as_str().to_owned();
        let send = |cx: &mut gpui::TestAppContext, msg: Msg| {
            browser
                .handle
                .update(cx, |view, window, cx| view.handle(msg, window, cx))
                .expect("the window is open");
            browser.redraw(cx);
            cx.run_until_parked();
        };

        send(cx, Msg::command("searchTabs"));
        assert!(crate::sidebar::search_tabs::is_open(&key));
        browser.host.press_page(&browser.window);
        cx.run_until_parked();
        assert!(
            !crate::sidebar::search_tabs::is_open(&key),
            "a press in the page closes Search Tabs"
        );

        send(cx, Msg::command("searchTabs"));
        assert!(crate::sidebar::search_tabs::is_open(&key));
        send(cx, Msg::CloseOverlays);
        assert!(!crate::sidebar::search_tabs::is_open(&key));

        browser
            .handle
            .update(cx, |view, window, cx| {
                crate::sidebar::icon_picker::open(
                    view,
                    crate::sidebar::icon_picker::Target::Tab(tab.clone()),
                    window,
                    cx,
                )
            })
            .expect("the window is open");
        browser.redraw(cx);
        cx.run_until_parked();
        assert!(crate::sidebar::icon_picker::is_open(&key));
        browser.host.press_page(&browser.window);
        cx.run_until_parked();
        assert!(
            !crate::sidebar::icon_picker::is_open(&key),
            "a press in the page closes the icon picker"
        );
    }

    #[gpui::test]
    fn the_tile_letters_editor_cuts_its_hole_and_closes_like_any_other_overlay(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::msg::Msg;
        let browser = slotted_browser(cx);
        let tab = browser.active();
        let key = browser.window.as_str().to_owned();
        crate::sidebar::tile_letters::open(&key, Some(tab));
        browser.redraw(cx);
        cx.run_until_parked();
        assert!(browser.bounds(cx, "tile-letters").is_some());
        assert!(
            browser
                .host
                .measured_page_holes()
                .iter()
                .any(|hole| hole.radius > 0.0),
            "the tile letters editor cuts its rounded hole"
        );
        assert!(browser.host.page_is_inert(&browser.window));
        browser
            .handle
            .update(cx, |view, window, cx| {
                view.handle(Msg::CloseOverlays, window, cx)
            })
            .expect("the window is open");
        cx.run_until_parked();
        assert!(crate::sidebar::tile_letters::open_tab(&key).is_none());
    }

    #[gpui::test]
    fn closing_overlays_cancels_an_open_tab_switcher(cx: &mut gpui::TestAppContext) {
        use crate::msg::Msg;
        use ardia_state::Action;
        let browser = crate::tests::support::Browser::open(cx);
        browser.act(
            cx,
            Action::UpdateSettings {
                patch: ardia_state::settings::SettingsPatch::new()
                    .set("tabSwitcherOrder", "inOrder"),
                from_sync: false,
            },
        );
        let first = browser.active();
        for i in 0..3 {
            browser.new_tab(cx, &format!("https://switch{i}.example/"));
        }
        browser.act(cx, Action::ActivateTab { tab: first.clone() });
        let switcher_keys = {
            let state = browser.state();
            let map = state.shortcut_map(ardia_state::shortcuts::Platform::current());
            crate::keybindings::keystroke(map.primary("tabSwitcher:forward").expect("bound"))
                .expect("typeable")
        };
        gpui::VisualTestContext::from_window(browser.handle.into(), cx)
            .simulate_modifiers_change(gpui::Modifiers::control());
        cx.simulate_keystrokes(browser.handle.into(), &switcher_keys);
        cx.run_until_parked();
        let key = browser.window.as_str().to_owned();
        assert!(crate::sidebar::tab_switcher::is_open(&key));
        browser
            .handle
            .update(cx, |view, window, cx| {
                view.handle(Msg::CloseOverlays, window, cx)
            })
            .expect("the window is open");
        cx.run_until_parked();
        assert!(
            !crate::sidebar::tab_switcher::is_open(&key),
            "closing overlays cancels the tab switcher"
        );
        assert_eq!(browser.active(), first, "a cancelled switch stays put");
    }
}
