use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use gpui::{
    AnyElement, App, ClickEvent, Element, ElementId, InteractiveElement, IntoElement, Modifiers,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point,
    Refineable, ScrollDelta, ScrollEvent, SharedString, StatefulInteractiveElement,
    StyleRefinement, Styled, Window, div, px,
};
use serde_json::{Value as JsonValue, json};

use crate::runtime::{Coalesce, EventSink};
use crate::snapshot::{MAX_DEPTH, Node, NodeKind, Snapshot};
use crate::style::{CompiledStyle, ThemePalette, sanitize_px};
use crate::widgets::{NativeWidgetRegistry, WidgetContext, WidgetEmitter};

pub struct Materializer<'a> {
    pub snapshot: &'a Arc<Snapshot>,
    pub widgets: &'a NativeWidgetRegistry,
    pub palette: &'a ThemePalette,
    pub sink: &'a EventSink,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MaterializeStats {
    pub elements: u32,
    pub skipped: u32,
}

impl Materializer<'_> {
    pub fn build(&self, window: &mut Window, cx: &mut App) -> (AnyElement, MaterializeStats) {
        let mut stats = MaterializeStats::default();
        let element = if self.snapshot.nodes.is_empty() {
            div().into_any_element()
        } else {
            let mut path = String::new();
            push_segment(&mut path, self.snapshot.nodes[0].key.as_deref(), 0);
            self.node(0, 0, &mut path, &mut stats, window, cx)
        };
        (element, stats)
    }

    #[allow(clippy::too_many_arguments)]
    fn node(
        &self,
        index: u32,
        depth: usize,
        path: &mut String,
        stats: &mut MaterializeStats,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let Some(node) = self.snapshot.nodes.get(index as usize) else {
            stats.skipped += 1;
            return div().into_any_element();
        };
        if depth > MAX_DEPTH {
            stats.skipped += 1;
            return div().into_any_element();
        }
        stats.elements += 1;
        let style = self.snapshot.style(node).map(Arc::as_ref);
        match &node.kind {
            NodeKind::Div => self.div(index, node, style, depth, path, stats, window, cx),
            NodeKind::Text(text) => text.clone().into_any_element(),
            NodeKind::Svg(path) => {
                let mut element = gpui::svg().size(px(16.0));
                if is_asset_path(path) {
                    element = element.path(path.clone());
                }
                if let Some(color) = self.palette.get("foreground") {
                    element = element.text_color(color);
                }
                self.finish(element, index, node, style)
            }
            NodeKind::Image(source) => {
                if is_asset_path(source) {
                    self.finish(gpui::img(source.clone()), index, node, style)
                } else {
                    self.finish(div(), index, node, style)
                }
            }
            NodeKind::Widget(widget) => {
                let id = path_id(path);
                let emitter = WidgetEmitter::new(
                    self.sink.clone(),
                    self.snapshot.generation,
                    self.snapshot.event_seq,
                    &widget.events,
                );
                match self.widgets.get(&widget.name) {
                    Some(native) => self.guarded(&widget.name, || {
                        native.render(
                            WidgetContext {
                                view: self.sink.view(),
                                id,
                                props: &widget.props,
                                style,
                                palette: self.palette,
                                emitter,
                            },
                            window,
                            cx,
                        )
                    }),
                    None => self.placeholder(format!("Unknown widget <{}>", widget.name)),
                }
            }
            NodeKind::Slot(name) => match self.widgets.slot(name) {
                Some(content) => {
                    let id = path_id(path);
                    let emitter = WidgetEmitter::new(
                        self.sink.clone(),
                        self.snapshot.generation,
                        self.snapshot.event_seq,
                        &[],
                    );
                    self.guarded(name, || {
                        content.render(
                            WidgetContext {
                                view: self.sink.view(),
                                id,
                                props: &JsonValue::Null,
                                style,
                                palette: self.palette,
                                emitter,
                            },
                            window,
                            cx,
                        )
                    })
                }
                None => div().into_any_element(),
            },
        }
    }

    fn guarded(&self, name: &SharedString, render: impl FnOnce() -> AnyElement) -> AnyElement {
        match catch_unwind(AssertUnwindSafe(render)) {
            Ok(element) => element,
            Err(_) => {
                log::error!(target: "ardia_shell", "native widget {name} panicked while rendering");
                self.placeholder(format!("<{name}> failed to render"))
            }
        }
    }

    fn placeholder(&self, message: String) -> AnyElement {
        let mut element = div().px(px(6.0)).py(px(2.0)).rounded(px(4.0)).text_xs();
        if let Some(color) = self.palette.get("danger") {
            element = element.text_color(color).border_1().border_color(color);
        }
        element.child(message).into_any_element()
    }

    fn element_id(&self, index: u32, node: &Node) -> ElementId {
        match &node.key {
            Some(key) => ElementId::Name(key.clone()),
            None => {
                ElementId::NamedInteger(SharedString::new_static("shell-node"), u64::from(index))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn div(
        &self,
        index: u32,
        node: &Node,
        style: Option<&CompiledStyle>,
        depth: usize,
        path: &mut String,
        stats: &mut MaterializeStats,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let mut element = div();
        for (position, child) in node.children.iter().enumerate() {
            if *child <= index {
                stats.skipped += 1;
                continue;
            }
            let parent = path.len();
            let key = self
                .snapshot
                .nodes
                .get(*child as usize)
                .and_then(|child| child.key.as_deref());
            push_segment(path, key, position);
            element = element.child(self.node(*child, depth + 1, path, stats, window, cx));
            path.truncate(parent);
        }
        self.finish(element, index, node, style)
    }

    fn finish<E>(
        &self,
        mut element: E,
        index: u32,
        node: &Node,
        style: Option<&CompiledStyle>,
    ) -> AnyElement
    where
        E: Element + InteractiveElement + Styled + 'static,
    {
        if let Some(style) = style {
            element.style().refine(&style.base);
            if let Some(hover) = &style.hover {
                let hover = hover.clone();
                element = element.hover(move |base| refined(base, &hover));
            }
        }
        let handlers = node.handlers;
        let generation = self.snapshot.generation;
        if let Some(handler) = handlers.mouse_down {
            let sink = self.sink.clone();
            element =
                element.on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, _, _| {
                    sink.send(
                        generation,
                        handler,
                        &mouse_payload(event.position, event.modifiers, Some(event.click_count)),
                    );
                });
        }
        if let Some(handler) = handlers.mouse_up {
            let sink = self.sink.clone();
            element = element.on_mouse_up(MouseButton::Left, move |event: &MouseUpEvent, _, _| {
                sink.send(
                    generation,
                    handler,
                    &mouse_payload(event.position, event.modifiers, Some(event.click_count)),
                );
            });
        }
        if let Some(handler) = handlers.mouse_move {
            let sink = self.sink.clone();
            element = element.on_mouse_move(move |event: &MouseMoveEvent, _, _| {
                sink.send_coalesced(
                    generation,
                    handler,
                    &mouse_payload(event.position, event.modifiers, None),
                    Coalesce::Latest,
                );
            });
        }
        if let Some(handler) = handlers.scroll {
            let sink = self.sink.clone();
            element = element.on_scroll(move |event: &ScrollEvent, _, _| {
                let (dx, dy, unit) = match event.delta {
                    ScrollDelta::Pixels(delta) => {
                        (f32::from(delta.x), f32::from(delta.y), "pixels")
                    }
                    ScrollDelta::Lines(delta) => (delta.x, delta.y, "lines"),
                };
                sink.send_coalesced(
                    generation,
                    handler,
                    &json!({ "dx": finite(dx), "dy": finite(dy), "unit": unit }),
                    Coalesce::SumScroll,
                );
            });
        }
        let needs_id = handlers.any_stateful()
            || style.is_some_and(|style| style.needs_id)
            || node.key.is_some();
        if !needs_id {
            return element.into_any_element();
        }
        let mut element = element.id(self.element_id(index, node));
        if let Some(active) = style.and_then(|style| style.active.clone()) {
            element = element.active(move |base| refined(base, &active));
        }
        if let Some(handler) = handlers.click {
            let sink = self.sink.clone();
            element = element.on_click(move |event: &ClickEvent, _, _| {
                let count = match event {
                    ClickEvent::Mouse(mouse) => Some(mouse.down.click_count),
                    _ => None,
                };
                sink.send(
                    generation,
                    handler,
                    &mouse_payload(event.position(), event.modifiers(), count),
                );
            });
        }
        if let Some(handler) = handlers.hover {
            let sink = self.sink.clone();
            element = element.on_hover(move |hovered: &bool, _, _| {
                sink.send_coalesced(
                    generation,
                    handler,
                    &json!({ "hovered": *hovered }),
                    Coalesce::Latest,
                );
            });
        }
        element.into_any_element()
    }
}

fn push_segment(path: &mut String, key: Option<&str>, position: usize) {
    use std::fmt::Write;
    let _ = match key {
        Some(key) => write!(path, "/k{}:{key}", key.len()),
        None => write!(path, "/p{position}"),
    };
}

fn path_id(path: &str) -> ElementId {
    ElementId::Name(SharedString::from(format!("shell-node{path}")))
}

pub const MAX_ASSET_PATH_BYTES: usize = 1024;

pub fn is_asset_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= MAX_ASSET_PATH_BYTES
        && !path.starts_with(['/', '~'])
        && !path.contains([':', '\\', '\0', '?', '#', '%'])
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

fn refined(mut base: StyleRefinement, extra: &StyleRefinement) -> StyleRefinement {
    base.refine(extra);
    base
}

fn finite(value: f32) -> f32 {
    sanitize_px(value).unwrap_or(0.0)
}

pub fn modifiers_payload(modifiers: Modifiers) -> JsonValue {
    json!({
        "shift": modifiers.shift,
        "control": modifiers.control,
        "alt": modifiers.alt,
        "platform": modifiers.platform,
    })
}

fn mouse_payload(
    position: Point<Pixels>,
    modifiers: Modifiers,
    clicks: Option<usize>,
) -> JsonValue {
    json!({
        "x": finite(f32::from(position.x)),
        "y": finite(f32::from(position.y)),
        "clickCount": clicks.unwrap_or(0),
        "modifiers": modifiers_payload(modifiers),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn widget_path(keys: &[(Option<&str>, usize)]) -> String {
        let mut path = String::new();
        for (key, position) in keys {
            push_segment(&mut path, *key, *position);
        }
        path
    }

    #[test]
    fn widget_paths_follow_keyed_ancestors_and_cannot_collide() {
        let row_a = widget_path(&[(None, 0), (Some("a"), 0), (None, 1)]);
        let moved_a = widget_path(&[(None, 0), (Some("a"), 1), (None, 1)]);
        assert_eq!(
            row_a, moved_a,
            "a keyed row keeps its path wherever it sits"
        );
        assert_ne!(
            widget_path(&[(None, 0), (Some("a/k1:b"), 0)]),
            widget_path(&[(None, 0), (Some("a"), 0), (Some("b"), 0)]),
            "length prefixes keep keys that look like paths apart"
        );
        assert_ne!(
            widget_path(&[(None, 0), (None, 0), (None, 1)]),
            widget_path(&[(None, 0), (None, 1), (None, 0)])
        );
    }

    #[test]
    fn only_plain_relative_asset_paths_reach_gpui() {
        for accepted in ["icons/close.svg", "brand/logo.png", "a.png"] {
            assert!(is_asset_path(accepted), "{accepted}");
        }
        for refused in [
            "",
            "https://tracker.example/pixel.png",
            "http://127.0.0.1:8080/a.png",
            "data:image/png;base64,AAAA",
            "file:///etc/passwd",
            "/etc/passwd",
            "~/Documents/a.png",
            "../outside.png",
            "icons/../../outside.png",
            "icons//a.png",
            "C:\\Windows\\a.png",
            "c:a.png",
            "a.png?x=1",
            "a.png#frag",
            "%2e%2e/a.png",
            "a\0.png",
        ] {
            assert!(!is_asset_path(refused), "{refused:?}");
        }
        assert!(!is_asset_path(&"a".repeat(MAX_ASSET_PATH_BYTES + 1)));
    }
}
