use std::{cell::Cell, rc::Rc};

use crate::{
    AnyElement, AnyView, App, AppContext as _, Bounds, Context, Element, ElementId, Entity,
    GlobalElementId, HitboxBehavior, InspectorElementId, InteractiveElement as _, IntoElement,
    LayoutId, Modifiers, MouseButton, MouseDownEvent, ParentElement as _, Pixels, Render, Style,
    Styled as _, TestAppContext, VisualTestContext, Window, deferred, div, fill, green, point, px,
    red, relative, size,
};

const BOMB_QUAD: f32 = 37.;
const DEFERRED_QUAD: f32 = 41.;
const SIBLING_QUAD: f32 = 29.;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Fuse {
    Prepaint,
    Paint,
}

struct Bomb {
    fuse: Fuse,
    child: AnyElement,
}

impl Bomb {
    fn new(fuse: Fuse) -> Self {
        Bomb {
            fuse,
            child: deferred(div().w(px(DEFERRED_QUAD)).h(px(DEFERRED_QUAD)).bg(green()))
                .into_any_element(),
        }
    }
}

impl Element for Bomb {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let child = self.child.request_layout(window, cx);
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [child], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        window.insert_hitbox(bounds, HitboxBehavior::BlockMouse);
        self.child.prepaint(window, cx);
        if self.fuse == Fuse::Prepaint {
            panic!("the bomb went off in prepaint");
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
        window.paint_quad(fill(
            Bounds::new(bounds.origin, size(px(BOMB_QUAD), px(BOMB_QUAD))),
            red(),
        ));
        window.on_mouse_event(|_: &MouseDownEvent, _, _, _| {});
        panic!("the bomb went off in paint");
    }
}

struct Guarded {
    child: AnyElement,
    broken: bool,
}

impl Guarded {
    fn new(child: AnyElement) -> Self {
        Guarded {
            child,
            broken: false,
        }
    }
}

impl Element for Guarded {
    type RequestLayoutState = ();
    type PrepaintState = Option<crate::CaughtPrepaintToken>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let child = &mut self.child;
        if let Some(layout) = window.catch_panic(cx, |window, cx| child.request_layout(window, cx))
        {
            return (layout, ());
        }
        self.child = div().into_any_element();
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let child = &mut self.child;
        let guard = Some(Rc::new(Cell::new(false)));
        match window.catch_prepaint_guarded(guard, cx, |window, cx| child.prepaint(window, cx)) {
            Some((_, token)) => token,
            None => {
                self.broken = true;
                None
            }
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.broken {
            return;
        }
        let child = &mut self.child;
        let token = prepaint.take();
        if window
            .catch_paint(token, cx, |window, cx| child.paint(window, cx))
            .is_none()
        {
            self.broken = true;
        }
    }
}

struct Stage {
    fuse: Option<Fuse>,
    view: Option<AnyView>,
    clicks: Rc<Cell<usize>>,
}

impl Render for Stage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let clicks = self.clicks.clone();
        let guarded = match (&self.view, self.fuse) {
            (Some(view), _) => view.clone().into_any_element(),
            (None, Some(fuse)) => Bomb::new(fuse).into_any_element(),
            (None, None) => div().into_any_element(),
        };
        div()
            .size_full()
            .relative()
            .child(
                div()
                    .id("underneath")
                    .absolute()
                    .size_full()
                    .on_mouse_down(MouseButton::Left, move |_, _, _| {
                        clicks.set(clicks.get() + 1)
                    }),
            )
            .child(div().absolute().size_full().child(Guarded::new(guarded)))
    }
}

fn quads_sized(window: &Window, edge: f32) -> usize {
    let scaled = edge * window.scale_factor();
    window
        .painted_quads()
        .iter()
        .filter(|quad| (quad.bounds.size.width.0 - scaled).abs() < 0.01)
        .count()
}

#[crate::test]
fn a_caught_panic_leaves_no_hitbox_deferred_draw_quad_or_listener_in_the_frame(
    cx: &mut TestAppContext,
) {
    for fuse in [Fuse::Prepaint, Fuse::Paint] {
        let clicks = Rc::new(Cell::new(0));
        let window = cx.add_window({
            let clicks = clicks.clone();
            move |_, _| Stage {
                fuse: Some(fuse),
                view: None,
                clicks,
            }
        });
        cx.run_until_parked();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        let (bomb_quads, deferred_quads, live_draws, listeners) = window
            .update(&mut visual, |_, window, _| {
                (
                    quads_sized(window, BOMB_QUAD),
                    quads_sized(window, DEFERRED_QUAD),
                    window
                        .rendered_frame
                        .deferred_draws
                        .iter()
                        .filter(|draw| draw.element.is_some())
                        .count(),
                    window.rendered_frame.mouse_listeners.len(),
                )
            })
            .unwrap();
        assert_eq!(bomb_quads, 0, "{fuse:?}: the quad painted before the panic");
        assert_eq!(
            deferred_quads, 0,
            "{fuse:?}: the deferred draw inserted before the panic"
        );
        assert_eq!(live_draws, 0, "{fuse:?}: deferred draws left to paint");
        let control_listeners = {
            let window = cx.add_window(|_, _| Stage {
                fuse: None,
                view: None,
                clicks: Rc::new(Cell::new(0)),
            });
            cx.run_until_parked();
            let mut visual = VisualTestContext::from_window(window.into(), cx);
            window
                .update(&mut visual, |_, window, _| {
                    window.rendered_frame.mouse_listeners.len()
                })
                .unwrap()
        };
        assert_eq!(
            listeners, control_listeners,
            "{fuse:?}: mouse listeners registered before the panic"
        );
        visual.simulate_click(point(px(5.), px(5.)), Modifiers::default());
        assert_eq!(
            clicks.get(),
            1,
            "{fuse:?}: the occluding hitbox inserted before the panic blocked the click"
        );
    }
}

struct Grenade {
    armed: bool,
    renders: usize,
}

impl Render for Grenade {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        if self.armed {
            panic!("the view failed to render");
        }
        div().size_full()
    }
}

struct Quiet;

#[crate::test]
fn a_view_that_panics_in_render_is_returned_and_later_updates_still_flush(cx: &mut TestAppContext) {
    let baseline = cx.read(|cx| cx.pending_update_depth());
    let grenade = cx.new(|_| Grenade {
        armed: true,
        renders: 0,
    });
    let window = cx.add_window({
        let grenade = grenade.clone();
        move |_, _| Stage {
            fuse: None,
            view: Some(grenade.into()),
            clicks: Rc::new(Cell::new(0)),
        }
    });
    cx.run_until_parked();
    let renders = cx.read(|cx| grenade.read(cx).renders);
    assert!(renders >= 1, "the view rendered and panicked");
    assert_eq!(
        cx.read(|cx| cx.pending_update_depth()),
        baseline,
        "the panicking render left an update open"
    );

    let caught = cx
        .update_window(window.into(), |_, window, cx| {
            window.catch_panic(cx, |_, cx| {
                grenade.update(cx, |grenade, _| {
                    if grenade.armed {
                        panic!("the update failed");
                    }
                })
            })
        })
        .unwrap();
    assert!(caught.is_none(), "the update panicked");
    assert_eq!(cx.read(|cx| cx.pending_update_depth()), baseline);

    let quiet: Entity<Quiet> = cx.new(|_| Quiet);
    let observed = Rc::new(Cell::new(0));
    let deferred_ran = Rc::new(Cell::new(false));
    let _observation = cx.update({
        let observed = observed.clone();
        let quiet = quiet.clone();
        move |cx| cx.observe(&quiet, move |_, _| observed.set(observed.get() + 1))
    });
    cx.update({
        let deferred_ran = deferred_ran.clone();
        let quiet = quiet.clone();
        move |cx| {
            quiet.update(cx, |_, cx| cx.notify());
            cx.defer(move |_| deferred_ran.set(true));
        }
    });
    cx.run_until_parked();
    assert_eq!(observed.get(), 1, "an unrelated notification was observed");
    assert!(deferred_ran.get(), "deferred work ran");

    grenade.update(cx, |grenade, cx| {
        grenade.armed = false;
        cx.notify();
    });
    cx.run_until_parked();
    let rendered_again = cx.read(|cx| grenade.read(cx).renders);
    assert!(
        rendered_again > renders,
        "the view that panicked renders again once it is fixed"
    );
}

struct SiblingStage {
    first_clicks: Rc<Cell<usize>>,
    second_clicks: Rc<Cell<usize>>,
}

impl Render for SiblingStage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let first_clicks = self.first_clicks.clone();
        let second_clicks = self.second_clicks.clone();
        div()
            .relative()
            .size(px(200.0))
            .child(
                div()
                    .absolute()
                    .left(px(0.0))
                    .top(px(0.0))
                    .size(px(80.0))
                    .on_mouse_down(MouseButton::Left, move |_, _, _| {
                        first_clicks.set(first_clicks.get() + 1);
                    }),
            )
            .child(Guarded::new(
                div()
                    .absolute()
                    .left(px(0.0))
                    .top(px(0.0))
                    .size(px(80.0))
                    .child(Bomb::new(Fuse::Paint))
                    .into_any_element(),
            ))
            .child(Guarded::new(
                div()
                    .absolute()
                    .left(px(100.0))
                    .top(px(0.0))
                    .size(px(80.0))
                    .on_mouse_down(MouseButton::Left, move |_, _, _| {
                        second_clicks.set(second_clicks.get() + 1);
                    })
                    .into_any_element(),
            ))
    }
}

#[crate::test]
fn paint_panic_in_first_guarded_sibling_keeps_second_sibling_hitbox(cx: &mut TestAppContext) {
    let first_clicks = Rc::new(Cell::new(0));
    let second_clicks = Rc::new(Cell::new(0));
    let window = cx.add_window(|_, _| SiblingStage {
        first_clicks: first_clicks.clone(),
        second_clicks: second_clicks.clone(),
    });
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.simulate_mouse_down(
        point(px(40.0), px(40.0)),
        MouseButton::Left,
        Modifiers::none(),
    );
    visual.simulate_mouse_up(
        point(px(40.0), px(40.0)),
        MouseButton::Left,
        Modifiers::none(),
    );
    visual.simulate_mouse_down(
        point(px(140.0), px(40.0)),
        MouseButton::Left,
        Modifiers::none(),
    );
    visual.simulate_mouse_up(
        point(px(140.0), px(40.0)),
        MouseButton::Left,
        Modifiers::none(),
    );
    assert_eq!(
        first_clicks.get(),
        1,
        "failed first sibling no longer blocks clicks underneath"
    );
    assert_eq!(
        second_clicks.get(),
        1,
        "healthy second sibling keeps its hitbox"
    );
}

#[crate::test]
fn deferred_child_panics_inside_guarded_view_are_caught_in_prepaint_and_paint(
    cx: &mut TestAppContext,
) {
    struct DeferredStage {
        fuse: Fuse,
    }

    impl Render for DeferredStage {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size(px(100.0)).child(Guarded::new(
                deferred(div().size(px(80.0)).child(Bomb::new(self.fuse))).into_any_element(),
            ))
        }
    }

    for fuse in [Fuse::Prepaint, Fuse::Paint] {
        let _window = cx.add_window(|_, _| DeferredStage { fuse });
        cx.run_until_parked();
    }
}

#[crate::test]
fn outer_deferred_paint_panic_discards_nested_guarded_deferred_and_recomputes_hit_test(
    cx: &mut TestAppContext,
) {
    struct NestedDeferredBomb {
        child: AnyElement,
        armed: bool,
    }

    impl Element for NestedDeferredBomb {
        type RequestLayoutState = ();
        type PrepaintState = ();

        fn id(&self) -> Option<ElementId> {
            None
        }

        fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
            None
        }

        fn request_layout(
            &mut self,
            _: Option<&GlobalElementId>,
            _: Option<&InspectorElementId>,
            window: &mut Window,
            cx: &mut App,
        ) -> (LayoutId, ()) {
            let child = self.child.request_layout(window, cx);
            let mut style = Style::default();
            style.size.width = relative(1.).into();
            style.size.height = relative(1.).into();
            (window.request_layout(style, [child], cx), ())
        }

        fn prepaint(
            &mut self,
            _: Option<&GlobalElementId>,
            _: Option<&InspectorElementId>,
            bounds: Bounds<Pixels>,
            _: &mut (),
            window: &mut Window,
            cx: &mut App,
        ) {
            window.insert_hitbox(bounds, HitboxBehavior::BlockMouse);
            self.child.prepaint(window, cx);
        }

        fn paint(
            &mut self,
            _: Option<&GlobalElementId>,
            _: Option<&InspectorElementId>,
            _: Bounds<Pixels>,
            _: &mut (),
            _: &mut (),
            window: &mut Window,
            cx: &mut App,
        ) {
            self.child.paint(window, cx);
            if self.armed {
                panic!("outer deferred paint panicked");
            }
        }
    }

    struct NestedDeferredStage {
        clicks: Rc<Cell<usize>>,
        armed: bool,
        outer_priority: usize,
        nested_priority: usize,
    }

    impl Render for NestedDeferredStage {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let clicks = self.clicks.clone();
            let nested = Guarded::new(
                deferred(
                    div()
                        .w(px(DEFERRED_QUAD))
                        .h(px(DEFERRED_QUAD))
                        .bg(green())
                        .occlude(),
                )
                .with_priority(self.nested_priority)
                .into_any_element(),
            )
            .into_any_element();
            div()
                .size(px(120.0))
                .relative()
                .child(div().id("underneath").absolute().size_full().on_mouse_down(
                    MouseButton::Left,
                    move |_, _, _| {
                        clicks.set(clicks.get() + 1);
                    },
                ))
                .child(
                    deferred(
                        div()
                            .absolute()
                            .left(px(70.0))
                            .top(px(70.0))
                            .w(px(SIBLING_QUAD))
                            .h(px(SIBLING_QUAD))
                            .bg(red()),
                    )
                    .with_priority(0),
                )
                .child(
                    div().absolute().size_full().child(Guarded::new(
                        deferred(NestedDeferredBomb {
                            child: nested,
                            armed: self.armed,
                        })
                        .with_priority(self.outer_priority)
                        .into_any_element(),
                    )),
                )
        }
    }

    for (outer_priority, nested_priority) in [(1, 2), (2, 1)] {
        let clicks = Rc::new(Cell::new(0));
        let window = cx.add_window({
            let clicks = clicks.clone();
            move |_, _| NestedDeferredStage {
                clicks,
                armed: false,
                outer_priority,
                nested_priority,
            }
        });
        cx.run_until_parked();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.simulate_mouse_move(point(px(10.0), px(10.0)), None, Modifiers::none());
        cx.run_until_parked();
        let healthy_hit_ids = window
            .update(&mut visual, |stage, window, cx| {
                let ids = window.mouse_hit_test.ids.clone();
                stage.armed = true;
                cx.notify();
                ids
            })
            .unwrap();
        cx.run_until_parked();
        let (nested_quads, sibling_quads, live_draws, hit_ids, expected_ids) = window
            .update(&mut visual, |_, window, _| {
                let live_draws = window
                    .rendered_frame
                    .deferred_draws
                    .iter()
                    .filter(|draw| draw.element.is_some())
                    .count();
                let expected = window.rendered_frame.hit_test(point(px(10.0), px(10.0)));
                (
                    quads_sized(window, DEFERRED_QUAD),
                    quads_sized(window, SIBLING_QUAD),
                    live_draws,
                    window.mouse_hit_test.ids.clone(),
                    expected.ids,
                )
            })
            .unwrap();
        assert_eq!(
            nested_quads, 0,
            "({outer_priority}, {nested_priority}): nested deferred draw under its own guard must not paint after outer deferred paint panics"
        );
        assert_eq!(
            sibling_quads, 1,
            "({outer_priority}, {nested_priority}): healthy unguarded deferred sibling painted before the panic must survive without repainting"
        );
        assert_eq!(
            live_draws, 1,
            "({outer_priority}, {nested_priority}): only the healthy sibling deferred draw remains active after panic"
        );
        assert_ne!(
            hit_ids, healthy_hit_ids,
            "({outer_priority}, {nested_priority}): mouse_hit_test must drop discarded occluding hitboxes immediately during paint"
        );
        assert_eq!(
            hit_ids, expected_ids,
            "({outer_priority}, {nested_priority}): mouse_hit_test must match the post-panic frame immediately without another input event"
        );
        visual.simulate_click(point(px(10.0), px(10.0)), Modifiers::default());
        assert_eq!(
            clicks.get(),
            1,
            "({outer_priority}, {nested_priority}): underlying element receives clicks after both outer and nested deferred hitboxes are discarded"
        );
    }
}

#[crate::test]
fn guarded_deferred_depth_overflow_is_caught_without_panicking_window_draw(
    cx: &mut TestAppContext,
) {
    struct DeepDeferred {
        remaining: usize,
        reached: Rc<Cell<usize>>,
        child: Option<AnyElement>,
    }

    impl Element for DeepDeferred {
        type RequestLayoutState = ();
        type PrepaintState = ();

        fn id(&self) -> Option<ElementId> {
            None
        }

        fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
            None
        }

        fn request_layout(
            &mut self,
            _: Option<&GlobalElementId>,
            _: Option<&InspectorElementId>,
            window: &mut Window,
            cx: &mut App,
        ) -> (LayoutId, ()) {
            let mut style = Style::default();
            style.size.width = px(10.).into();
            style.size.height = px(10.).into();
            if let Some(child) = self.child.as_mut() {
                let child_id = child.request_layout(window, cx);
                (window.request_layout(style, [child_id], cx), ())
            } else {
                (window.request_layout(style, [], cx), ())
            }
        }

        fn prepaint(
            &mut self,
            _: Option<&GlobalElementId>,
            _: Option<&InspectorElementId>,
            _: Bounds<Pixels>,
            _: &mut (),
            window: &mut Window,
            cx: &mut App,
        ) {
            self.reached.set(self.reached.get() + 1);
            if let Some(child) = self.child.as_mut() {
                child.prepaint(window, cx);
            }
            if self.remaining > 0 {
                let mut next = DeepDeferred {
                    remaining: self.remaining - 1,
                    reached: self.reached.clone(),
                    child: None,
                }
                .into_any_element();
                next.layout_as_root(crate::AvailableSpace::min_size(), window, cx);
                window.defer_draw(next, point(px(0.), px(0.)), 1, None);
            }
        }

        fn paint(
            &mut self,
            _: Option<&GlobalElementId>,
            _: Option<&InspectorElementId>,
            _: Bounds<Pixels>,
            _: &mut (),
            _: &mut (),
            window: &mut Window,
            cx: &mut App,
        ) {
            if let Some(child) = self.child.as_mut() {
                child.paint(window, cx);
            }
        }
    }

    struct OverflowStage {
        reached: Rc<Cell<usize>>,
    }

    impl Render for OverflowStage {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size(px(100.0)).child(Guarded::new(
                DeepDeferred {
                    remaining: 12,
                    reached: self.reached.clone(),
                    child: None,
                }
                .into_any_element(),
            ))
        }
    }

    let reached = Rc::new(Cell::new(0));
    let window = cx.add_window({
        let reached = reached.clone();
        move |_, _| OverflowStage { reached }
    });
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    let live_draws = window
        .update(&mut visual, |_, window, _| {
            window
                .rendered_frame
                .deferred_draws
                .iter()
                .filter(|draw| draw.element.is_some())
                .count()
        })
        .unwrap();
    assert_eq!(
        reached.get(),
        11,
        "initial prepaint plus 10 deferred rounds must run before tripping the depth 10 guard"
    );
    assert_eq!(live_draws, 0);

    struct CachedChain {
        depth: usize,
        renders: Rc<Cell<usize>>,
    }

    impl Render for CachedChain {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.renders.set(self.renders.get() + 1);
            let mut node = div()
                .w(px(DEFERRED_QUAD))
                .h(px(DEFERRED_QUAD))
                .bg(green())
                .into_any_element();
            for _ in 0..self.depth {
                node = deferred(node).with_priority(1).into_any_element();
            }
            div().size(px(10.)).child(node)
        }
    }

    struct CachedOverflowStage {
        chain: Entity<CachedChain>,
        wrap_outer: bool,
    }

    impl Render for CachedOverflowStage {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let cached = self
                .chain
                .clone()
                .cached(crate::StyleRefinement::default().size(px(10.)));
            let inner = if self.wrap_outer {
                deferred(cached).with_priority(1).into_any_element()
            } else {
                cached.into_any_element()
            };
            div().size(px(100.0)).child(Guarded::new(inner))
        }
    }

    let chain_renders = Rc::new(Cell::new(0));
    let chain = cx.new({
        let chain_renders = chain_renders.clone();
        move |_| CachedChain {
            depth: 10,
            renders: chain_renders,
        }
    });
    let cached_window = cx.add_window(move |_, _| CachedOverflowStage {
        chain,
        wrap_outer: false,
    });
    cx.run_until_parked();
    assert_eq!(chain_renders.get(), 1);
    let mut cached_visual = VisualTestContext::from_window(cached_window.into(), cx);
    let before_quads = cached_window
        .update(&mut cached_visual, |_, window, _| {
            quads_sized(window, DEFERRED_QUAD)
        })
        .unwrap();
    assert_eq!(
        before_quads, 1,
        "10-deep deferred subtree within the limit must paint its leaf quad"
    );
    cached_window
        .update(&mut cached_visual, |stage, _, cx| {
            stage.wrap_outer = true;
            cx.notify();
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        chain_renders.get(),
        1,
        "cached 10-deep deferred subtree must replay from cache when pushed past depth 10"
    );
    let (after_quads, after_live_draws) = cached_window
        .update(&mut cached_visual, |_, window, _| {
            let live = window
                .rendered_frame
                .deferred_draws
                .iter()
                .filter(|draw| draw.element.is_some())
                .count();
            (quads_sized(window, DEFERRED_QUAD), live)
        })
        .unwrap();
    assert_eq!(
        after_quads, 0,
        "guard must trip and suppress the cached leaf quad when replay exceeds depth 10"
    );
    assert_eq!(
        after_live_draws, 0,
        "no deferred draw from the tripped guard remains active after cached depth overflow"
    );
}

#[crate::test]
fn cached_guarded_deferred_replay_propagates_raised_priority_and_guard_to_grandchild(
    cx: &mut TestAppContext,
) {
    struct CachedGrandchild {
        renders: Rc<Cell<usize>>,
    }

    impl Render for CachedGrandchild {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.renders.set(self.renders.get() + 1);
            deferred(
                div()
                    .absolute()
                    .left(px(0.0))
                    .top(px(0.0))
                    .w(px(DEFERRED_QUAD))
                    .h(px(DEFERRED_QUAD))
                    .bg(green()),
            )
            .with_priority(1)
        }
    }

    struct CachedMiddle {
        grandchild: Entity<CachedGrandchild>,
        renders: Rc<Cell<usize>>,
    }

    impl Render for CachedMiddle {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.renders.set(self.renders.get() + 1);
            deferred(
                div().size(px(120.0)).child(
                    self.grandchild
                        .clone()
                        .cached(crate::StyleRefinement::default().size(px(120.0))),
                ),
            )
            .with_priority(1)
        }
    }

    struct OuterBomb {
        middle: AnyElement,
        armed: bool,
    }

    impl Element for OuterBomb {
        type RequestLayoutState = ();
        type PrepaintState = ();

        fn id(&self) -> Option<ElementId> {
            None
        }

        fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
            None
        }

        fn request_layout(
            &mut self,
            _: Option<&GlobalElementId>,
            _: Option<&InspectorElementId>,
            window: &mut Window,
            cx: &mut App,
        ) -> (LayoutId, ()) {
            let child = self.middle.request_layout(window, cx);
            (window.request_layout(Style::default(), [child], cx), ())
        }

        fn prepaint(
            &mut self,
            _: Option<&GlobalElementId>,
            _: Option<&InspectorElementId>,
            _: Bounds<Pixels>,
            _: &mut (),
            window: &mut Window,
            cx: &mut App,
        ) {
            self.middle.prepaint(window, cx);
        }

        fn paint(
            &mut self,
            _: Option<&GlobalElementId>,
            _: Option<&InspectorElementId>,
            _: Bounds<Pixels>,
            _: &mut (),
            _: &mut (),
            window: &mut Window,
            cx: &mut App,
        ) {
            if self.armed {
                panic!("outer paint panicked with raised priority");
            }
            self.middle.paint(window, cx);
        }
    }

    struct CachedReplayStage {
        middle: Entity<CachedMiddle>,
        outer_priority: usize,
        armed: bool,
    }

    impl Render for CachedReplayStage {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size(px(120.0)).child(Guarded::new(
                deferred(OuterBomb {
                    middle: self
                        .middle
                        .clone()
                        .cached(crate::StyleRefinement::default().size(px(120.0)))
                        .into_any_element(),
                    armed: self.armed,
                })
                .with_priority(self.outer_priority)
                .into_any_element(),
            ))
        }
    }

    let middle_renders = Rc::new(Cell::new(0));
    let grandchild_renders = Rc::new(Cell::new(0));
    let grandchild = cx.new({
        let grandchild_renders = grandchild_renders.clone();
        move |_| CachedGrandchild {
            renders: grandchild_renders,
        }
    });
    let middle = cx.new({
        let middle_renders = middle_renders.clone();
        move |_| CachedMiddle {
            grandchild,
            renders: middle_renders,
        }
    });
    let window = cx.add_window(move |_, _| CachedReplayStage {
        middle,
        outer_priority: 1,
        armed: false,
    });
    cx.run_until_parked();
    assert_eq!(middle_renders.get(), 1);
    assert_eq!(grandchild_renders.get(), 1);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    let initial_quads = window
        .update(&mut visual, |_, window, _| {
            quads_sized(window, DEFERRED_QUAD)
        })
        .unwrap();
    assert_eq!(initial_quads, 1);
    window
        .update(&mut visual, |stage, _, cx| {
            stage.outer_priority = 5;
            stage.armed = true;
            cx.notify();
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        middle_renders.get(),
        1,
        "middle view must hit prepaint cache on the priority-raising frame"
    );
    assert_eq!(
        grandchild_renders.get(),
        1,
        "grandchild view must hit prepaint cache on the priority-raising frame"
    );
    let grandchild_quads = window
        .update(&mut visual, |_, window, _| {
            quads_sized(window, DEFERRED_QUAD)
        })
        .unwrap();
    assert_eq!(
        grandchild_quads, 0,
        "cached grandchild deferred draw must inherit raised outer priority and guard"
    );
}
