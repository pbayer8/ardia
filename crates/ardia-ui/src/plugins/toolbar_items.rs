use std::sync::Arc;

use ardia_state::WindowId;
use ardia_theme::tokens::TypeSize;
use gpui::{
    AnyElement, FontWeight, Hsla, IntoElement, ParentElement, SharedString, Styled, div, prelude::*,
};

use super::model::{Anchor, PluginHost, Tone, ToolbarBadge, ToolbarEntry};
use super::shortcuts::{toolbar_badge_text, toolbar_badge_text_number};
use super::tokens::{icon_named, toolbar_item};
use crate::host::UiHost;
use crate::look::Palette;
use crate::primitives::controls::IconButton;
use crate::primitives::pop_up_menu::{self, PopUpChoice};
use crate::scale::px;

pub fn label_of(entry: &ToolbarEntry) -> Option<String> {
    entry
        .state
        .label
        .clone()
        .flatten()
        .filter(|label| !label.is_empty())
}

pub fn label_width(label: &str) -> f32 {
    toolbar_item::LABEL_MAX.min(
        (label.encode_utf16().count() as f32 * toolbar_item::LABEL_CHAR).ceil()
            + toolbar_item::LABEL_PAD * 2.0,
    )
}

fn item_width(entry: &ToolbarEntry, button: f32) -> f32 {
    button + label_of(entry).map_or(0.0, |label| label_width(&label) + toolbar_item::GAP * 2.0)
}

pub fn items_width(items: &[ToolbarEntry], button: f32) -> f32 {
    if items.is_empty() {
        return 0.0;
    }
    let total: f32 = items
        .iter()
        .map(|entry| item_width(entry, button) + toolbar_item::GAP)
        .sum();
    total - toolbar_item::GAP + toolbar_item::EDGE
}

fn sidebar_fit(
    items: &mut [ToolbarEntry],
    button: f32,
    room: f32,
    has_menu: bool,
) -> (usize, bool, f32) {
    let full_width = (items_width(items, button) - toolbar_item::EDGE).max(0.0);
    if full_width <= room {
        return (items.len(), false, full_width);
    }
    let pitch = button + toolbar_item::GAP;
    let slots = (((room + toolbar_item::GAP) / pitch).floor().max(0.0) as usize).min(items.len());
    let overflow = has_menu && slots > 0 && slots < items.len();
    let direct = slots - usize::from(overflow);
    for entry in &mut items[..direct] {
        entry.state.label = None;
    }
    let width = (slots as f32 * pitch - toolbar_item::GAP).max(0.0);
    (direct, overflow, width)
}

fn tone_color(tone: Option<Tone>, p: &Palette) -> Option<Hsla> {
    match tone? {
        Tone::Accent => Some(p.accent),
        Tone::Success => Some(p.success),
        Tone::Warning => Some(p.warning),
        Tone::Destructive => Some(p.destructive),
        Tone::Default | Tone::Secondary | Tone::Tertiary => None,
    }
}

pub fn badge_text(badge: &ToolbarBadge) -> Option<String> {
    match badge {
        ToolbarBadge::Dot => None,
        ToolbarBadge::Count(0) => None,
        ToolbarBadge::Count(n) => Some(toolbar_badge_text_number(*n)),
        ToolbarBadge::Text(text) if text.is_empty() => None,
        ToolbarBadge::Text(text) => Some(toolbar_badge_text(text)),
    }
}

#[derive(Clone, Copy)]
pub struct ToolbarPosition {
    pub top: f32,
    pub right: f32,
    pub viewport_width: f32,
    pub top_offset: f32,
}

pub struct ToolbarPlace {
    pub position: Option<ToolbarPosition>,
    pub button: f32,
    pub button_radius: f32,
    pub pill: Hsla,
    pub ink: Hsla,
}

fn anchors(items: &[ToolbarEntry], position: ToolbarPosition, button: f32) -> Vec<Anchor> {
    let mut x =
        position.viewport_width - position.right - items_width(items, button) + toolbar_item::EDGE;
    items
        .iter()
        .map(|entry| {
            let anchor = Anchor {
                x,
                y: position.top + position.top_offset,
                width: button,
                height: button,
            };
            x += item_width(entry, button) + toolbar_item::GAP;
            anchor
        })
        .collect()
}

thread_local! {
    static SHOWN_ANCHORS: std::cell::RefCell<std::collections::HashMap<(WindowId, String), (Anchor, Anchor)>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

fn shown(window: &WindowId, plugin: &str, item: &str) -> Option<(Anchor, Anchor)> {
    SHOWN_ANCHORS.with(|shown| {
        shown
            .borrow()
            .get(&(window.clone(), format!("{plugin}:{item}")))
            .copied()
    })
}

pub fn shown_anchor(window: &WindowId, plugin: &str, item: &str) -> Option<Anchor> {
    shown(window, plugin, item).map(|(button, _)| button)
}

pub fn shown_item(window: &WindowId, plugin: &str, item: &str) -> Option<Anchor> {
    shown(window, plugin, item).map(|(_, whole)| whole)
}

pub fn forget_shown_anchors(window: &WindowId) {
    SHOWN_ANCHORS.with(|shown| shown.borrow_mut().retain(|(w, _), _| w != window));
}

#[cfg(test)]
pub(crate) fn kept_for(window: &WindowId) -> Vec<(&'static str, usize)> {
    vec![(
        "toolbar_items::SHOWN_ANCHORS",
        SHOWN_ANCHORS.with(|shown| shown.borrow().keys().filter(|(w, _)| w == window).count()),
    )]
}

fn note_shown_anchors(window: &WindowId, keys: &[String], anchors: &[(Anchor, Anchor)]) -> bool {
    SHOWN_ANCHORS.with(|shown| {
        let mut shown = shown.borrow_mut();
        let before = shown.len();
        shown.retain(|(w, key), _| w != window || keys.contains(key));
        let mut changed = shown.len() != before;
        for (key, anchor) in keys.iter().zip(anchors) {
            let previous = shown.insert((window.clone(), key.clone()), *anchor);
            changed |= previous != Some(*anchor);
        }
        changed
    })
}

fn drawn_anchors(items: &[gpui::Bounds<gpui::Pixels>], button: f32) -> Vec<(Anchor, Anchor)> {
    items
        .iter()
        .map(|bounds| {
            let (x, y) = (
                crate::scale::points(bounds.origin.x),
                crate::scale::points(bounds.origin.y),
            );
            let (width, height) = (
                crate::scale::points(bounds.size.width),
                crate::scale::points(bounds.size.height),
            );
            let icon = Anchor {
                x,
                y: y + (height - button) / 2.0,
                width: button,
                height: button,
            };
            (
                icon,
                Anchor {
                    x,
                    y,
                    width,
                    height,
                },
            )
        })
        .collect()
}

pub fn toolbar_items(
    plugins: &Arc<dyn PluginHost>,
    window: &WindowId,
    place: &ToolbarPlace,
    p: &Palette,
) -> Option<(AnyElement, f32)> {
    render_items(plugins, window, place, p, None)
}

fn render_items(
    plugins: &Arc<dyn PluginHost>,
    window: &WindowId,
    place: &ToolbarPlace,
    p: &Palette,
    sidebar: Option<(&Arc<dyn UiHost>, f32)>,
) -> Option<(AnyElement, f32)> {
    if !plugins.window_eligible(window) {
        forget_shown_anchors(window);
        return None;
    }
    let mut items = plugins.toolbar_items();
    let (direct, overflow, width) = match sidebar {
        Some((host, room)) => sidebar_fit(&mut items, place.button, room, host.native_menus()),
        None => (items.len(), false, items_width(&items, place.button)),
    };
    if direct == 0 && !overflow {
        forget_shown_anchors(window);
        return None;
    }
    let open = plugins.popover(window);
    let anchors = place
        .position
        .map(|position| anchors(&items, position, place.button));
    let keys: Vec<String> = items
        .iter()
        .take(if overflow { items.len() } else { direct })
        .map(|entry| format!("{}:{}", entry.plugin, entry.id))
        .collect();
    let (shown_window, button) = (window.clone(), place.button);
    let element = div()
        .debug_selector(|| "plugin-toolbar-items".into())
        .when_some(place.position, |this, position| {
            this.absolute()
                .top(px(position.top))
                .right(px(position.right))
        })
        .flex_none()
        .flex()
        .items_center()
        .gap(px(toolbar_item::GAP))
        .on_children_prepainted(move |buttons, window, _| {
            let mut anchors = drawn_anchors(&buttons, button);
            if overflow && let Some(anchor) = anchors.last().copied() {
                anchors.resize(keys.len(), anchor);
            }
            if note_shown_anchors(&shown_window, &keys, &anchors) {
                window.on_next_frame(|window, _| window.refresh());
            }
        })
        .children(items[..direct].iter().enumerate().map(|(index, entry)| {
            let anchor = anchors.as_ref().map(|anchors| anchors[index]);
            let active = open
                .as_ref()
                .is_some_and(|o| o.plugin == entry.plugin && o.item == entry.id);
            item_button(plugins, window, entry, anchor, active, place, p)
        }))
        .children(sidebar.filter(|_| overflow).map(|(host, _)| {
            overflow_button(
                host,
                plugins,
                window,
                &items[direct..],
                open.as_ref(),
                place,
                p,
            )
        }))
        .into_any_element();
    Some((element, width))
}

fn item_symbol(entry: &ToolbarEntry) -> &str {
    entry
        .state
        .icon
        .as_deref()
        .or(entry.icon.as_deref())
        .unwrap_or("puzzlepiece")
}

fn overflow_button(
    host: &Arc<dyn UiHost>,
    plugins: &Arc<dyn PluginHost>,
    window: &WindowId,
    items: &[ToolbarEntry],
    open: Option<&super::model::PluginPopover>,
    place: &ToolbarPlace,
    p: &Palette,
) -> IconButton {
    let choices: Vec<_> = items
        .iter()
        .map(|entry| {
            let active = open.is_some_and(|o| o.plugin == entry.plugin && o.item == entry.id);
            PopUpChoice::new(
                label_of(entry).map_or_else(
                    || entry.title.clone(),
                    |label| format!("{} — {label}", entry.title),
                ),
                active,
                Vec::new(),
            )
            .symbol(item_symbol(entry).to_owned())
        })
        .collect();
    let active = choices.iter().any(|choice| choice.checked);
    let items: Vec<_> = items
        .iter()
        .map(|entry| (entry.plugin.clone(), entry.id.clone()))
        .collect();
    let host = Arc::clone(host);
    let plugins = Arc::clone(plugins);
    let window_id = window.clone();
    toolbar_icon_button(
        "plugin-toolbar-overflow",
        "ellipsis",
        place,
        None,
        active,
        "More Plugin Buttons".to_owned(),
        p,
    )
    .on_click(move |_, window, cx| {
        let plugins = Arc::clone(&plugins);
        let window_id = window_id.clone();
        let items = items.clone();
        pop_up_menu::show_native(&host, &choices, window, cx, move |index, _, _| {
            if let Some((plugin, item)) = items.get(index)
                && let Some(anchor) = shown_anchor(&window_id, plugin, item)
            {
                plugins.run_toolbar_item(&window_id, plugin, item, anchor);
            }
        });
    })
}

fn toolbar_icon_button(
    key: &str,
    glyph: &str,
    place: &ToolbarPlace,
    role: Option<Hsla>,
    active: bool,
    tooltip: String,
    p: &Palette,
) -> IconButton {
    IconButton::new(SharedString::from(key.to_owned()), icon_named(glyph), p)
        .symbol_name(glyph.to_owned())
        .square(place.button, place.button_radius)
        .glyph(toolbar_item::GLYPH)
        .color(role.unwrap_or(p.icon))
        .fills(p.toolbar_hover, p.toolbar_pressed)
        .toggled(active.then_some(p.toolbar_pressed))
        .tooltip(tooltip, p)
}

fn item_button(
    plugins: &Arc<dyn PluginHost>,
    window: &WindowId,
    entry: &ToolbarEntry,
    anchor: Option<Anchor>,
    active: bool,
    place: &ToolbarPlace,
    p: &Palette,
) -> AnyElement {
    let state = &entry.state;
    let role = tone_color(state.tone, p);
    let glyph = item_symbol(entry);
    let tooltip = state
        .tooltip
        .clone()
        .flatten()
        .or_else(|| entry.tooltip.clone())
        .unwrap_or_else(|| entry.title.clone());
    let press = {
        let plugins = Arc::clone(plugins);
        let window = window.clone();
        let plugin = entry.plugin.clone();
        let item = entry.id.clone();
        move || {
            if let Some(anchor) = shown_anchor(&window, &plugin, &item).or(anchor) {
                plugins.run_toolbar_item(&window, &plugin, &item, anchor);
            }
        }
    };
    let press_label = press.clone();
    let badge_fill = role.unwrap_or(p.destructive);
    let badge = state.badge.clone().flatten();
    let label = label_of(entry);
    let key = format!("plugin-toolbar:{}", entry.key);
    div()
        .flex()
        .items_center()
        .child(
            div()
                .relative()
                .child(
                    toolbar_icon_button(&key, glyph, place, role, active, tooltip, p)
                        .on_click(move |_, _, _| press()),
                )
                .when_some(badge, |this, badge| match badge_text(&badge) {
                    None if badge == ToolbarBadge::Dot => this.child(
                        div()
                            .absolute()
                            .right(px(toolbar_item::LABEL_PAD))
                            .top(px(toolbar_item::LABEL_PAD))
                            .size(px(toolbar_item::DOT))
                            .rounded_full()
                            .bg(badge_fill),
                    ),
                    None => this,
                    Some(text) => this.child(
                        div()
                            .absolute()
                            .right(px(toolbar_item::BADGE_RIGHT))
                            .bottom(px(toolbar_item::BADGE_BOTTOM))
                            .child(super::surface::badge(text, badge_fill, p.on_accent, true)),
                    ),
                }),
        )
        .when_some(label, |this, label| {
            this.child(
                div()
                    .id(SharedString::from(format!("{key}:label")))
                    .ml(px(toolbar_item::GAP * 2.0))
                    .w(px(label_width(&label)))
                    .h(px(toolbar_item::GLYPH_BOX))
                    .px(px(toolbar_item::LABEL_PAD))
                    .rounded(px(toolbar_item::LABEL_PILL_RADIUS))
                    .bg(place.pill)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(px(TypeSize::Caption.points()))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(role.unwrap_or(place.ink))
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        press_label();
                    })
                    .child(div().truncate().child(label)),
            )
        })
        .into_any_element()
}

pub fn mount(
    c: &crate::window::chrome::Chrome,
    row: &ardia_theme::layout::toolbar::ToolbarRow,
    ink: &crate::content::toolbar::ToolbarInk,
    right: f32,
    pane_right: f32,
) -> Option<(AnyElement, f32)> {
    let button = row.extension_button;
    let card = c.layout.card;
    mount_at(
        c,
        ToolbarPlace {
            position: Some(ToolbarPosition {
                top: row.center - button / 2.0,
                right,
                viewport_width: card.x + pane_right,
                top_offset: card.y,
            }),
            button,
            button_radius: ardia_theme::tokens::radius::toolbar(),
            pill: ink.pill,
            ink: ink.text,
        },
    )
}

pub fn mount_sidebar(
    c: &crate::window::chrome::Chrome,
    shown: bool,
    room: f32,
) -> Option<(AnyElement, f32)> {
    let plugins = c
        .host
        .plugins()
        .filter(|plugins| shown || plugins.popover(&c.window.id).is_some());
    let Some(plugins) = plugins else {
        forget_shown_anchors(&c.window.id);
        return None;
    };
    let ink = crate::content::toolbar::ink_for(c, None);
    render_items(
        &plugins,
        &c.window.id,
        &ToolbarPlace {
            position: None,
            button: crate::sidebar::FIELD_CONTROL_BOX,
            button_radius: crate::content::toolbar::sidebar_field_row().button_radius,
            pill: ink.pill,
            ink: ink.text,
        },
        c.p,
        Some((c.host, room)),
    )
}

fn mount_at(c: &crate::window::chrome::Chrome, place: ToolbarPlace) -> Option<(AnyElement, f32)> {
    let Some(plugins) = c.host.plugins() else {
        forget_shown_anchors(&c.window.id);
        return None;
    };
    toolbar_items(&plugins, &c.window.id, &place, c.p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::model::ToolbarUpdate;

    fn entry(label: Option<&str>) -> ToolbarEntry {
        ToolbarEntry {
            key: "p:i".into(),
            plugin: "p".into(),
            id: "i".into(),
            title: "Item".into(),
            icon: None,
            tooltip: None,
            state: ToolbarUpdate {
                label: Some(label.map(str::to_owned)),
                ..ToolbarUpdate::default()
            },
        }
    }

    #[test]
    fn sidebar_labels_compact_and_extra_buttons_overflow_without_using_the_extension_slot() {
        use ardia_theme::layout::{DEFAULT_SIDEBAR_WIDTH, SIDEBAR_MIN_WIDTH, toolbar};

        let button = crate::sidebar::FIELD_CONTROL_BOX;
        let controls = crate::sidebar::field_buttons(true, false, false);
        let plugin_room = |width| {
            crate::sidebar::field_accessory_room(width, Some(controls)) - button - toolbar::ITEM_GAP
        };
        let long_label = "A toolbar label that reaches the maximum width";
        let mut pair = vec![entry(Some(long_label)); 2];
        let room = plugin_room(DEFAULT_SIDEBAR_WIDTH);
        assert_eq!(items_width(&pair, button) - toolbar_item::EDGE, 250.0);
        let (direct, overflow, width) = sidebar_fit(&mut pair, button, room, true);
        assert_eq!((direct, overflow, width), (2, false, 50.0));
        assert!(width <= room);
        assert!(pair.iter().all(|item| label_of(item).is_none()));

        let mut three = vec![entry(Some(long_label)); 3];
        let (direct, overflow, width) = sidebar_fit(&mut three, button, room, true);
        assert_eq!((direct, overflow, width), (1, true, 50.0));
        assert!(width <= room);
        assert_eq!(label_of(&three[1]).as_deref(), Some(long_label));

        let room = plugin_room(SIDEBAR_MIN_WIDTH);
        let (direct, overflow, width) = sidebar_fit(&mut three, button, room, true);
        assert_eq!((direct, overflow, width), (0, true, 24.0));
        assert!(width <= room);
        assert_eq!(
            sidebar_fit(&mut three, button, button - 1.0, true),
            (0, false, 0.0)
        );
    }

    #[test]
    fn widths_follow_the_old_toolbar_math() {
        assert_eq!(items_width(&[], 28.0), 0.0);
        assert_eq!(items_width(&[entry(None)], 28.0), 34.0);
        assert_eq!(label_width("abc"), 32.0);
        assert_eq!(label_width(&"x".repeat(40)), 96.0);
        assert_eq!(
            items_width(&[entry(Some("abc")), entry(None)], 28.0),
            28.0 + 36.0 + 2.0 + 28.0 + 6.0
        );
        assert_eq!(badge_text(&ToolbarBadge::Count(0)), None);
        assert_eq!(badge_text(&ToolbarBadge::Count(1200)), Some("999+".into()));
        assert_eq!(badge_text(&ToolbarBadge::Dot), None);
        let position = ToolbarPosition {
            top: 10.0,
            right: 100.0,
            viewport_width: 1000.0,
            top_offset: 0.0,
        };
        let anchors = anchors(&[entry(None), entry(None)], position, 28.0);
        assert_eq!(anchors[0].x, 1000.0 - 100.0 - 64.0 + 6.0);
        assert_eq!(anchors[1].x, anchors[0].x + 30.0);
    }
}
