use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Context, Element, ElementId, Entity, EntityId, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Pixels, Render, SharedString, Size, StyleRefinement,
    Styled, Window, canvas, div, prelude::*,
};

use crate::window::chrome::Chrome;
use crate::window::panes::ChromeProps;

pub type Build = Box<dyn Fn(&Chrome) -> AnyElement>;
pub type ReuseHook = Rc<dyn Fn(&mut Window, &mut App)>;

const KEEP_RENDERS: u64 = 240;

struct Building {
    pane: EntityId,
    props: Rc<ChromeProps>,
    stamp: u64,
}

struct Slot {
    entity: Entity<Part>,
    used: u64,
    _stir_watch: gpui::Subscription,
}

thread_local! {
    static BUILDING: RefCell<Option<Building>> = const { RefCell::new(None) };
    static INLINE: Cell<bool> = const { Cell::new(false) };
    static DRAWING_PART: Cell<Option<EntityId>> = const { Cell::new(None) };
    static INLINE_PART: Cell<bool> = const { Cell::new(false) };
    static UNDER_MOVING_CLIP: Cell<bool> = const { Cell::new(false) };
    static SLOTS: RefCell<HashMap<(EntityId, SharedString), Slot>> = RefCell::new(HashMap::new());
    static HOOKS: RefCell<Vec<ReuseHook>> = const { RefCell::new(Vec::new()) };
    static COLLECTING: Cell<usize> = const { Cell::new(0) };
    static ACTIVE: RefCell<HashMap<EntityId, Instant>> = RefCell::new(HashMap::new());
    static LIVE_PANES: RefCell<HashMap<EntityId, bool>> = RefCell::new(HashMap::new());
    static PART_STACK: RefCell<Vec<EntityId>> = const { RefCell::new(Vec::new()) };
    static HOLED_PARTS: RefCell<std::collections::HashSet<EntityId>> =
        RefCell::new(std::collections::HashSet::new());
}

pub fn note_live(pane: EntityId, live: bool) {
    LIVE_PANES.with(|panes| panes.borrow_mut().insert(pane, live));
}

fn drawn_live(pane: EntityId) -> bool {
    LIVE_PANES.with(|panes| panes.borrow().get(&pane).copied().unwrap_or(false))
}

const ACTIVE_FOR: Duration = Duration::from_millis(1000);

pub fn note_activity(pane: EntityId) {
    ACTIVE.with(|active| {
        active
            .borrow_mut()
            .insert(pane, crate::sidebar::motion_clock::now())
    });
}

pub fn note_building_activity() {
    if let Some(pane) = BUILDING.with(|cell| cell.borrow().as_ref().map(|b| b.pane)) {
        note_activity(pane);
    }
}

pub fn active(pane: EntityId) -> bool {
    ACTIVE.with(|active| {
        active
            .borrow()
            .get(&pane)
            .is_some_and(|at| crate::sidebar::motion_clock::since(*at) < ACTIVE_FOR)
    })
}

pub fn building_in<R>(
    pane: EntityId,
    props: &Rc<ChromeProps>,
    stamp: u64,
    f: impl FnOnce() -> R,
) -> R {
    if stamp.is_multiple_of(KEEP_RENDERS) {
        SLOTS.with(|slots| {
            slots
                .borrow_mut()
                .retain(|(owner, _), slot| *owner != pane || slot.used + KEEP_RENDERS >= stamp)
        });
    }
    let previous = BUILDING.with(|cell| {
        cell.replace(Some(Building {
            pane,
            props: Rc::clone(props),
            stamp,
        }))
    });
    let result = f();
    BUILDING.with(|cell| *cell.borrow_mut() = previous);
    result
}

pub fn inline_while<R>(inline: bool, f: impl FnOnce() -> R) -> R {
    let previous = INLINE.with(|cell| cell.replace(inline || cell.get()));
    let result = f();
    INLINE.with(|cell| cell.set(previous));
    result
}

pub fn invalidate(pane: EntityId, cx: &mut App) {
    let parts: Vec<EntityId> = SLOTS.with(|slots| {
        slots
            .borrow()
            .iter()
            .filter(|((owner, _), _)| *owner == pane)
            .map(|(_, slot)| slot.entity.entity_id())
            .collect()
    });
    for part in parts {
        cx.notify(part);
    }
}

pub fn forget(pane: EntityId) {
    ACTIVE.with(|active| active.borrow_mut().remove(&pane));
    LIVE_PANES.with(|panes| panes.borrow_mut().remove(&pane));
    SLOTS.with(|slots| slots.borrow_mut().retain(|(owner, _), _| *owner != pane));
}

fn in_inline_part<R>(f: impl FnOnce() -> R) -> R {
    let previous = INLINE_PART.with(|cell| cell.replace(true));
    let result = f();
    INLINE_PART.with(|cell| cell.set(previous));
    result
}

fn in_part<R>(part: EntityId, f: impl FnOnce() -> R) -> R {
    let previous = DRAWING_PART.with(|cell| cell.replace(Some(part)));
    PART_STACK.with_borrow_mut(|stack| stack.push(part));
    let result = f();
    PART_STACK.with_borrow_mut(|stack| stack.pop());
    DRAWING_PART.with(|cell| cell.set(previous));
    result
}

pub fn enclosing_parts() -> Vec<EntityId> {
    PART_STACK.with_borrow(Clone::clone)
}

pub fn note_hole_in(parts: &[EntityId]) {
    HOLED_PARTS.with_borrow_mut(|holed| holed.extend(parts.iter().copied()));
}

pub(crate) fn reuse_size(
    part: EntityId,
    size: Option<gpui::Size<gpui::Pixels>>,
    reshaped: bool,
    live: bool,
    was_live: bool,
) -> Option<gpui::Size<gpui::Pixels>> {
    let holed = take_holed_part(part);
    size.filter(|_| reuses_cache(reshaped, live, was_live, holed))
}

pub(crate) fn reuses_cache(reshaped: bool, live: bool, was_live: bool, holed: bool) -> bool {
    !reshaped && !live && !was_live && !holed
}

fn take_holed_part(part: EntityId) -> bool {
    HOLED_PARTS.with_borrow_mut(|holed| holed.remove(&part))
}

pub fn paint_under_moving_clip<R>(paint: impl FnOnce() -> R) -> R {
    let previous = UNDER_MOVING_CLIP.with(|cell| cell.replace(true));
    let result = paint();
    UNDER_MOVING_CLIP.with(|cell| cell.set(previous));
    result
}

pub fn drawing_part() -> Option<EntityId> {
    DRAWING_PART.with(Cell::get)
}

#[cfg(test)]
pub(crate) fn collecting_reuse_hooks(collect: impl FnOnce()) -> Vec<ReuseHook> {
    let mark = HOOKS.with(|hooks| hooks.borrow().len());
    COLLECTING.with(|depth| depth.set(depth.get() + 1));
    collect();
    COLLECTING.with(|depth| depth.set(depth.get() - 1));
    HOOKS.with(|hooks| hooks.borrow_mut().drain(mark..).collect())
}

pub fn on_reuse(hook: impl FnOnce() -> ReuseHook) {
    if COLLECTING.with(Cell::get) > 0 {
        let hook = hook();
        HOOKS.with(|hooks| hooks.borrow_mut().push(hook));
    }
}

pub(crate) fn sidebar_part(
    c: &Chrome,
    key: impl Into<SharedString>,
    deps: u64,
    live: bool,
    build: impl Fn(&Chrome) -> AnyElement + 'static,
) -> AnyElement {
    part_keyed_by(c, key, deps, false, live, build)
}

pub(crate) fn tab_keyed_part(
    c: &Chrome,
    key: impl Into<SharedString>,
    tab_deps: u64,
    live: bool,
    build: impl Fn(&Chrome) -> AnyElement + 'static,
) -> AnyElement {
    part_keyed_by(c, key, tab_deps, true, live, build)
}

pub(crate) fn tab_deps<'a>(
    tabs: impl IntoIterator<Item = &'a std::sync::Arc<ardia_state::tabs::Tab>>,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for tab in tabs {
        std::sync::Arc::as_ptr(tab).hash(&mut hasher);
    }
    hasher.finish()
}

fn part_keyed_by(
    c: &Chrome,
    key: impl Into<SharedString>,
    deps: u64,
    tab_keyed: bool,
    live: bool,
    build: impl Fn(&Chrome) -> AnyElement + 'static,
) -> AnyElement {
    if INLINE_PART.with(Cell::get) || drawing_part().is_some() {
        return build(c);
    }
    let inline = INLINE.with(Cell::get);
    let target = BUILDING.with(|cell| {
        cell.borrow().as_ref().and_then(|b| {
            let built = b.props.chrome();
            let same_chrome = std::ptr::eq(c.sections, built.sections)
                && std::ptr::eq(c.state, built.state)
                && std::ptr::eq(c.window, built.window);
            same_chrome.then(|| (b.pane, Rc::clone(&b.props), b.stamp))
        })
    });
    let Some((pane, props, stamp)) = target else {
        return build(c);
    };
    PartElement {
        key: key.into(),
        pane,
        props,
        stamp,
        deps,
        tab_keyed,
        live,
        inline,
        build: Some(Box::new(build)),
        child: None,
    }
    .into_any_element()
}

pub struct Part {
    pane: Option<EntityId>,
    props: Option<Rc<ChromeProps>>,
    deps: u64,
    build: Option<Build>,
    renders: u64,
    size: Option<Size<Pixels>>,
    content: Rc<Cell<Option<Size<Pixels>>>>,
    hooks: Vec<ReuseHook>,
    live: bool,
}

impl Part {
    fn new(_: &mut Context<Self>) -> Self {
        Part {
            pane: None,
            props: None,
            deps: 0,
            build: None,
            renders: 0,
            size: None,
            content: Rc::new(Cell::new(None)),
            hooks: Vec::new(),
            live: false,
        }
    }
}

impl Render for Part {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        if let Some(pane) = self.pane.filter(|pane| drawn_live(*pane)) {
            note_activity(pane);
        }
        let (Some(props), Some(build)) = (self.props.clone(), self.build.as_ref()) else {
            return div().into_any_element();
        };
        let content = Rc::clone(&self.content);
        div()
            .w_full()
            .flex()
            .flex_col()
            .relative()
            .child(in_part(cx.entity_id(), || {
                props.with_window(window, |chrome, _| build(&chrome.ink()))
            }))
            .child(
                canvas(
                    move |bounds, _, _| content.set(Some(bounds.size)),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element()
    }
}

struct Placed {
    entity: Entity<Part>,
    element: AnyElement,
    renders: u64,
    cached: bool,
}

struct PartElement {
    key: SharedString,
    pane: EntityId,
    props: Rc<ChromeProps>,
    stamp: u64,
    deps: u64,
    tab_keyed: bool,
    live: bool,
    inline: bool,
    build: Option<Build>,
    child: Option<Placed>,
}

impl PartElement {
    fn entity(&self, cx: &mut App) -> Entity<Part> {
        let slot_key = (self.pane, self.key.clone());
        let found = SLOTS.with(|slots| {
            let mut slots = slots.borrow_mut();
            slots.get_mut(&slot_key).map(|slot| {
                slot.used = self.stamp;
                slot.entity.clone()
            })
        });
        if let Some(entity) = found {
            return entity;
        }
        let entity = cx.new(Part::new);
        let pane = self.pane;
        let _stir_watch = cx.observe(&entity, move |_, _| {
            crate::window::panes::note_stirred(pane)
        });
        SLOTS.with(|slots| {
            slots.borrow_mut().insert(
                slot_key,
                Slot {
                    entity: entity.clone(),
                    used: self.stamp,
                    _stir_watch,
                },
            )
        });
        entity
    }
}

impl Element for PartElement {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let entity = self.entity(cx);
        let props = Rc::clone(&self.props);
        if self.inline {
            entity.update(cx, |part, _| part.props = None);
            let build = self.build.take();
            let mut element = in_inline_part(|| {
                let contents = build.map(|build| props.with_window(window, |c, _| build(&c.ink())));
                div()
                    .id(ElementId::View(entity.entity_id()))
                    .w_full()
                    .flex()
                    .flex_col()
                    .relative()
                    .children(contents)
                    .into_any_element()
            });
            let layout = in_inline_part(|| element.request_layout(window, cx));
            self.child = Some(Placed {
                entity,
                element,
                renders: 0,
                cached: false,
            });
            return (layout, ());
        }
        let (pane, deps, live, tab_keyed) = (self.pane, self.deps, self.live, self.tab_keyed);
        let build = self.build.take();
        let part_id = entity.entity_id();
        let (cached_size, renders) = entity.update(cx, |part, _| {
            let reshaped = part.props.as_ref().is_none_or(|old| {
                !Rc::ptr_eq(old, &props)
                    && !if tab_keyed {
                        old.same_for_tab_keyed_parts(&props)
                    } else {
                        old.same_for_parts(&props)
                    }
            }) || part.deps != deps;
            part.pane = Some(pane);
            part.props = Some(props);
            part.deps = deps;
            part.build = build;
            let was_live = std::mem::replace(&mut part.live, live);
            let cached_size = reuse_size(part_id, part.size, reshaped, live, was_live);
            (cached_size, part.renders)
        });
        let mut element = match cached_size {
            Some(size) => entity
                .clone()
                .cached(
                    StyleRefinement::default()
                        .flex_none()
                        .w(size.width)
                        .h(size.height),
                )
                .into_any_element(),
            None => entity.clone().into_any_element(),
        };
        let layout = in_part(entity.entity_id(), || element.request_layout(window, cx));
        self.child = Some(Placed {
            entity,
            element,
            renders,
            cached: cached_size.is_some(),
        });
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let Some(placed) = self.child.as_mut() else {
            return;
        };
        if self.inline {
            let element = &mut placed.element;
            in_inline_part(|| element.prepaint(window, cx));
            return;
        }
        let mark = HOOKS.with(|hooks| hooks.borrow().len());
        COLLECTING.with(|depth| depth.set(depth.get() + 1));
        let element = &mut placed.element;
        in_part(placed.entity.entity_id(), || element.prepaint(window, cx));
        COLLECTING.with(|depth| depth.set(depth.get() - 1));
        let collected: Vec<ReuseHook> = HOOKS.with(|hooks| {
            let mut hooks = hooks.borrow_mut();
            if COLLECTING.with(Cell::get) > 0 {
                hooks[mark..].to_vec()
            } else {
                hooks.drain(mark..).collect()
            }
        });
        let (before, cached) = (placed.renders, placed.cached);
        let (replay, outgrown) = placed.entity.update(cx, |part, _| {
            if part.renders == before {
                return (Some(part.hooks.clone()), false);
            }
            part.hooks = collected;
            let content = part.content.get().unwrap_or(bounds.size);
            let outgrown = cached && content != bounds.size;
            part.size = Some(if cached { content } else { bounds.size });
            (None, outgrown)
        });
        if outgrown {
            let part = placed.entity.entity_id();
            window.on_next_frame(move |_, cx| cx.notify(part));
        }
        if let Some(hooks) = replay {
            for hook in &hooks {
                hook(window, cx);
            }
            if COLLECTING.with(Cell::get) > 0 {
                HOOKS.with(|stack| stack.borrow_mut().extend(hooks));
            }
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(placed) = self.child.as_mut() {
            placed.element.paint(window, cx);
            if UNDER_MOVING_CLIP.with(Cell::get) {
                let part = placed.entity.entity_id();
                window.on_next_frame(move |_, cx| cx.notify(part));
            }
        }
    }
}

#[cfg(test)]
mod hole_tests {
    use super::*;

    #[gpui::test]
    fn a_hole_marks_every_part_it_was_built_in_so_none_of_them_is_cached(
        cx: &mut gpui::TestAppContext,
    ) {
        let outer = cx.new(|_| ()).entity_id();
        let inner = cx.new(|_| ()).entity_id();
        let built_in = in_part(outer, || in_part(inner, enclosing_parts));
        assert_eq!(built_in, vec![outer, inner]);
        assert!(enclosing_parts().is_empty());
        note_hole_in(&built_in);
        assert!(take_holed_part(outer), "the outer part is drawn fresh");
        assert!(take_holed_part(inner), "and so is the inner one");
        assert!(
            !take_holed_part(inner),
            "until a later frame draws the hole again"
        );
    }
}
