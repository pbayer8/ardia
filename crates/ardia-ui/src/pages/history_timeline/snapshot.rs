mod chrome;
mod hover;
mod restore;
mod timeline_card;
mod top;

pub(super) use hover::{ContextCard, PutBackPulse};
pub(super) use restore::PendingRestore;

use super::super::history_timeline_model::{Lane, Snapshot};
use super::{FolderKey, INFERRED_LAYOUT_LABEL, TimelineSession, TimelineView, Visit};
use crate::look::{Look, Palette};
use crate::primitives::a11y::Accessible;
use crate::primitives::controls::{focus_ring, keyboard_focus, keyboard_only};
use crate::primitives::favicon::{Favicon, render_favicon};
use crate::primitives::glass::pinned_grid_glass_group;
use crate::primitives::icons::{Icon, icon};
use crate::primitives::tokens::space;
use crate::scale::px;
use crate::sidebar::folders::folder_name;
use crate::sidebar::{
    clear_divider, floating_sidebar_border, folders, group_list, pinned_grid, row_look, tab_row,
};
use crate::window::chrome::Chrome;
use crate::window::layout::{ARC_FIELD_GAP, Rect};
use ardia_state::groups::GroupColor;
use ardia_state::model::EffectiveLayout;
use ardia_state::settings::{FolderStyle, MinimalismPinnedIcons};
use ardia_theme::layout::sidebar;
use gpui::{
    AnyElement, App, BoxShadow, Hsla, IntoElement, ParentElement, SharedString, Styled, Window,
    div, prelude::*,
};
use std::collections::{BTreeMap, HashMap};

pub(crate) struct SnapshotAppearance {
    pub(crate) look: Look,
    floating: bool,
    tile_style: pinned_grid::TileStyle,
    fade_unloaded: bool,
    dim_sleeping: bool,
    bare_unloaded: bool,
    balanced: bool,
    letters: bool,
    folder_style: FolderStyle,
    row_fill: [row_look::RowFill; 2],
    row_ink: [Hsla; 2],
    row_glow: Vec<BoxShadow>,
    text_size: f32,
    icon_size: f32,
}

impl SnapshotAppearance {
    pub(crate) fn of(c: &Chrome) -> Self {
        let ink = c.ink();
        let settings = &c.state.settings;
        Self {
            look: ink.look.clone(),
            floating: !c.state.sidebar_shown(c.window.id.as_str()),
            tile_style: pinned_grid::TileStyle::of(&ink),
            fade_unloaded: settings.fade_unloaded_tabs,
            dim_sleeping: settings.strike_sleeping_tabs,
            bare_unloaded: !settings.closed_top_app_tiles,
            balanced: settings.balanced_top_apps,
            letters: row_look::quiet(c)
                && settings.minimalism_pinned_icons != MinimalismPinnedIcons::Logos,
            folder_style: settings.folder_style,
            row_fill: [
                row_look::row_fill(&ink, false, false),
                row_look::row_fill(&ink, true, false),
            ],
            row_ink: [
                row_look::title_color(&ink, false),
                row_look::title_color(&ink, true),
            ],
            row_glow: row_look::selected_glow(&ink),
            text_size: row_look::title_size(&ink),
            icon_size: row_look::icon_size(&ink),
        }
    }

    pub(super) fn folder(
        &self,
        key: &str,
        color: Option<GroupColor>,
        expanded: bool,
    ) -> AnyElement {
        group_list::sidebar_folder(
            tab_row::row_id("history-folder-art", key),
            &self.look,
            self.folder_style,
            color,
            expanded,
        )
    }
}

struct Row<'a> {
    lane: &'a Lane,
    visit: &'a Visit,
    meta: &'a Snapshot,
}

impl<'a> Row<'a> {
    fn at(lane: &'a Lane, at: i64) -> Option<Self> {
        let meta = lane.snapshot_at(at)?;
        let stop = lane.visits.partition_point(|visit| visit.at <= at);
        let visit = lane.visits.get(stop.checked_sub(1)?)?;
        Some(Self { lane, visit, meta })
    }

    fn accessible_title(&self) -> SharedString {
        placement_label(self.meta).map_or_else(
            || self.visit.title.clone().into(),
            |placement| format!("{} · {placement}", self.visit.title).into(),
        )
    }
}

pub(super) fn placement_label(meta: &Snapshot) -> Option<String> {
    let mut parts = Vec::new();
    if meta.tile {
        parts.push("Top App".to_owned());
        if let Some(folder) = &meta.tile_folder {
            parts.push(folder_name(&folder.name));
        }
    } else {
        if meta.pinned {
            parts.push("Pinned tab".to_owned());
        }
        if !meta.groups.is_empty() {
            parts.push(
                meta.groups
                    .iter()
                    .map(|g| folder_name(&g.name))
                    .collect::<Vec<_>>()
                    .join(" › "),
            );
        } else if meta.grouped_at_visit == Some(true) {
            parts.push("Grouped when visited".to_owned());
        }
    }
    if meta.inferred {
        parts.push(INFERRED_LAYOUT_LABEL.to_owned());
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

impl TimelineSession {
    pub(crate) fn page_top_padding(&self) -> f32 {
        self.page_padding.top
    }

    pub(crate) fn place_floating_bar(
        &mut self,
        layout: &mut crate::window::layout::ChromeLayout,
        page: Rect,
        compact: bool,
        full_screen: bool,
    ) {
        if layout.layout == EffectiveLayout::TopStrip {
            use crate::sidebar::tab_strip::{PEEK_HEIGHT, PEEK_LEFT, PEEK_TOP};
            let left = page.x.max(PEEK_LEFT);
            let right = page.right().min(layout.width - PEEK_LEFT);
            let strip = Rect::new(
                left,
                page.y.max(PEEK_TOP),
                (right - left).max(0.),
                PEEK_HEIGHT,
            );
            let row = ardia_theme::layout::toolbar::row(compact);
            let address = Rect::new(page.x, strip.bottom() + PEEK_TOP, page.w, row.height);
            self.floating_address = Some(address);
            self.page_padding.top = address.bottom() - page.y;
            layout.strip = Some(strip);
            layout.lights = (!full_screen).then(|| {
                let [x, y] = ardia_theme::layout::lights::TOP_STRIP_CENTER;
                [strip.x + x, strip.y + y]
            });
        } else if let Some(previous) = layout.peek {
            let width = previous.w.min(page.w);
            let x = previous.x.clamp(page.x, (page.right() - width).max(page.x));
            let y = previous.y.max(page.y);
            let panel = Rect::new(
                x,
                y,
                width,
                (previous.bottom().min(page.bottom()) - y).max(0.),
            );
            let gutter = layout.frame.peek.left;
            if layout.trailing {
                self.page_padding.right = (page.right() - panel.x + gutter).min(page.w);
            } else {
                self.page_padding.left = (panel.right() - page.x + gutter).min(page.w);
            }
            if let Some(lights) = &mut layout.lights {
                lights[0] += panel.x - previous.x;
                lights[1] += panel.y - previous.y;
            }
            if let Some(handle) = &mut layout.resize {
                let edge = if layout.trailing {
                    panel.x
                } else {
                    panel.right()
                };
                handle.x = edge - handle.w / 2.;
                handle.y += panel.y - previous.y;
                handle.h = (panel.bottom() - handle.y).max(0.);
            }
            layout.peek = Some(panel);
        }
    }

    pub(crate) fn tab_bar(
        &self,
        c: &Chrome,
        rect: Rect,
        floating: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let view = self.view(c.host, &c.window.id, c.look, cx);
        let mut appearance = SnapshotAppearance::of(c);
        appearance.floating = floating;
        render(
            &view,
            &appearance,
            c,
            rect,
            self.floating_address.unwrap_or(c.layout.card),
            window,
            cx,
        )
    }
}

fn render(
    view: &TimelineView,
    appearance: &SnapshotAppearance,
    c: &Chrome,
    rect: Rect,
    address: Rect,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let ui = view.ui.read(cx);
    if !cx.reduce_motion()
        && ui
            .put_back_pulse
            .as_ref()
            .is_some_and(|pulse| pulse.moment == ui.moment)
    {
        window.request_animation_frame();
    }
    let day = ui.slice.clone();
    let at = if day.is_some() {
        ui.playhead
    } else {
        ui.clock_at
    };
    let selection = ui.selected.clone();
    let selected = selection.as_deref();
    let mut rows: Vec<_> = day
        .iter()
        .flat_map(|day| &day.lanes)
        .filter_map(|lane| Row::at(lane, at))
        .collect();
    let mut windows = BTreeMap::new();
    for row in &rows {
        let score = (
            Some(row.lane.id.as_str()) == selected,
            row.meta.in_window,
            !row.lane.reconstructed,
            row.visit.at,
        );
        let current = windows.entry(row.meta.window.as_str()).or_insert(score);
        *current = (*current).max(score);
    }
    let chosen = view
        .ui
        .read(cx)
        .snapshot_window
        .as_deref()
        .and_then(|key| windows.get_key_value(key).map(|(key, _)| *key))
        .or_else(|| {
            windows
                .iter()
                .max_by_key(|(_, score)| *score)
                .map(|(key, _)| *key)
        });
    let keys: Vec<_> = windows.keys().copied().collect();
    let window_index = keys.iter().position(|key| Some(*key) == chosen);
    rows.retain(|row| Some(row.meta.window.as_str()) == chosen);
    rows.sort_by_key(|row| (row.meta.order.unwrap_or(usize::MAX), row.lane.start));
    let selected = if rows.iter().any(|row| row.meta.active.is_some()) {
        rows.iter()
            .filter(|row| row.meta.active == Some(true))
            .max_by_key(|row| row.visit.at)
            .map(|row| row.lane.id.as_str())
    } else {
        selected
    };
    let p = &appearance.look.p;
    let top = c.layout.layout == EffectiveLayout::TopStrip;
    let floating = appearance.floating;
    let leading = if c.layout.lights.is_some_and(|[x, y]| rect.contains(x, y)) {
        crate::sidebar::header::INDICATOR_X
    } else {
        sidebar::INSET
    };
    let row = ardia_theme::layout::toolbar::row(c.state.settings.compact_toolbar);
    let top_toolbar = top.then(|| {
        crate::content::toolbar::plan(
            row,
            address.w,
            c.layout.frame.radius,
            c.state.settings.show_sidebar_button,
            false,
            0,
        )
    });
    let caption_room = top_toolbar
        .as_ref()
        .map_or(rect.w - leading - sidebar::INSET, |plan| {
            (plan.field_left - 2. * sidebar::INSET).max(0.)
        });
    let recorded = !rows.is_empty() && rows.iter().all(|row| row.lane.reconstructed);
    let caption = chrome::Caption {
        at,
        recorded,
        windows: &keys,
        selected_window: window_index.unwrap_or(0),
        room: caption_room,
    }
    .render(view, if top { &c.look.surface().p } else { p }, window, cx)
    .when(top, |s| s.w(px(caption_room)).h_full())
    .when(!top, |s| {
        s.h(px(c.layout.header))
            .pl(px(leading))
            .pr(px(sidebar::INSET))
    });
    let restore = view.restore_snapshot_button(&rows, &appearance.look, top, window, cx);
    let base = if !floating {
        div()
    } else if top {
        crate::sidebar::tab_strip::peek_frame(&appearance.look)
    } else {
        chrome::floating_surface(c, rect, window)
    };
    let panel = base
        .id("history-tab-snapshot")
        .debug_selector(|| "history-tab-snapshot".into())
        .absolute()
        .left(px(rect.x))
        .top(px(rect.y))
        .w(px(rect.w))
        .h(px(rect.h))
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .occlude()
        .flex();
    if let Some(plan) = top_toolbar {
        let end = sidebar::INSET;
        let restore_width =
            crate::sidebar::tab_strip::faces::measured_width("Restore Snapshot", 13., window)
                + 13.
                + space::XS
                + 2. * sidebar::INSET;
        let strip_width = (rect.w - leading - restore_width - end).max(0.);
        let strip = top::render(view, appearance, &rows, selected, strip_width, window, cx);
        let panel = panel
            .items_center()
            .pl(px(leading))
            .pr(px(end))
            .child(strip)
            .child(
                div()
                    .w(px(restore_width))
                    .flex_none()
                    .flex()
                    .justify_end()
                    .child(restore),
            );
        let address_row = div()
            .absolute()
            .left(px(address.x))
            .top(px(address.y))
            .w(px(address.w))
            .h(px(row.height))
            .px(px(sidebar::INSET))
            .flex()
            .items_center()
            .gap(px(sidebar::INSET))
            .child(caption)
            .child(div().w(px(plan.field_width)).child(chrome::exit_field(
                view,
                &c.surface(),
                window,
                cx,
            )));
        return div()
            .absolute()
            .inset_0()
            .child(panel)
            .child(address_row)
            .into_any_element();
    }
    let sidebar = Sidebar {
        view,
        appearance,
        selected,
        width: rect.w,
    };
    let tiles = sidebar.tiles(&rows, window, cx);
    let (pins, regular): (Vec<_>, Vec<_>) = rows
        .iter()
        .filter(|row| !row.meta.tile)
        .partition(|row| row.meta.pinned || row.meta.groups.iter().any(|g| g.pinned));
    let pinned = sidebar.list(&pins, 0, "pinned", window, cx);
    let list = sidebar.list(&regular, 0, "tabs", window, cx);
    let empty = rows.is_empty();
    let mut content = div()
        .id("history-snapshot-scroll")
        .track_scroll(&view.ui.read(cx).snapshot_scroll)
        .debug_selector(|| "history-snapshot-scroll".into())
        .relative()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(px(sidebar::row_gap()))
        .px(px(sidebar::INSET))
        .pb(px(16.));
    if !tiles.is_empty() {
        content = content.child(
            pinned_grid::grid_frame(
                "history-snapshot-tiles",
                rect.w - 2. * sidebar::INSET,
                view.host.clone(),
            )
            .flex_wrap()
            .flex_none()
            .pb(px(5.))
            .children(tiles),
        );
    }
    if empty {
        content = content.child(
            div()
                .px(px(6.))
                .text_size(px(11.))
                .text_color(p.text_secondary)
                .child("No tab layout recorded at this time"),
        );
    } else {
        let divide = !pinned.is_empty() && !list.is_empty();
        content = content
            .children(pinned)
            .when(divide, |body| {
                body.child(
                    clear_divider::divider_frame(
                        "history-snapshot-divider",
                        appearance.look.text_size.clear_divider_height(),
                    )
                    .child(clear_divider::divider_line(p.divider)),
                )
            })
            .children(list);
    }
    panel
        .flex_col()
        .child(caption)
        .child(
            div()
                .flex_none()
                .mx(px(sidebar::INSET))
                .mb(px(ARC_FIELD_GAP))
                .child(chrome::exit_field(view, &c.ink(), window, cx)),
        )
        .child(content)
        .child(
            div()
                .flex_none()
                .mx(px(sidebar::INSET))
                .my(px(sidebar::INSET))
                .child(restore),
        )
        .when(floating, |s| {
            s.child(floating_sidebar_border(c.look, c.layout.frame.peek.radius))
        })
        .into_any_element()
}

struct Sidebar<'a> {
    view: &'a TimelineView,
    appearance: &'a SnapshotAppearance,
    selected: Option<&'a str>,
    width: f32,
}

fn scale_with_face<S: Styled + IntoElement>(frame: S, face: &mut gpui::Stateful<gpui::Div>) -> S {
    frame.when_some(face.style().scale.take(), |frame, scale| frame.scale(scale))
}

impl Sidebar<'_> {
    fn list(
        &self,
        rows: &[&Row<'_>],
        depth: usize,
        section: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        let mut grouped = HashMap::<&str, Vec<&Row<'_>>>::new();
        for &row in rows {
            if let Some(group) = row.meta.groups.get(depth) {
                grouped.entry(group.id.as_str()).or_default().push(row);
            }
        }
        let mut items = Vec::new();
        let style = self.appearance;
        let p = &style.look.p;
        for &row in rows {
            let Some(group) = row.meta.groups.get(depth) else {
                items.push(tab(self.view, style, row, self.selected, window, cx));
                continue;
            };
            let Some(members) = grouped.remove(group.id.as_str()) else {
                continue;
            };
            let key = FolderKey::Group(group.id.clone());
            let collapsed = !self.view.folder_open(&key, cx);
            let color = group.color.as_deref().and_then(GroupColor::from_key);
            let (fill, border, at_rest) =
                group_list::group_surface(color, (p.group_box, p.group_stroke));
            let element_key = format!("{section}:{}", group.id);
            let id = tab_row::row_id("history-group", &element_key);
            let focus = keyboard_focus(&id, true, window, cx);
            let label = folder_name(&group.name);
            let heading = if group.pinned {
                format!("{label} · Pinned folder")
            } else {
                label.clone()
            };
            let title_ink =
                group_list::group_title_color(style.look.dark, style.look.high_contrast);
            let mut header = keyboard_only(group_list::group_header(id), &focus)
                .a11y_button(heading)
                .aria_expanded(!collapsed)
                .when(focus.is_focused(window), |s| {
                    s.child(focus_ring(
                        p.form_accent,
                        group_list::GROUP_INNER_RADIUS,
                        false,
                    ))
                })
                .cursor_pointer()
                .hover(|s| s.bg(p.tab_hover))
                .child(style.folder(&element_key, color, !collapsed))
                .child(
                    group_list::group_title(
                        label.clone().into(),
                        title_ink,
                        style.look.points(13.),
                        style.look.points(18.),
                    )
                    .child(group_list::disclosure(
                        title_ink.alpha(0.5),
                        if collapsed { 0. } else { 1. },
                    )),
                )
                .map(|face| {
                    hover::attach_group(
                        face,
                        self.view,
                        style,
                        &row.meta.window,
                        key,
                        label.into(),
                        cx,
                    )
                });
            let shown: Vec<_> = if collapsed {
                let selected = members
                    .iter()
                    .find(|r| Some(r.lane.id.as_str()) == self.selected);
                let held_group = selected
                    .and_then(|row| row.meta.groups.get(depth + 1))
                    .map(|g| g.id.clone());
                members
                    .into_iter()
                    .filter(|row| {
                        Some(row.lane.id.as_str()) == self.selected
                            || held_group.as_ref().is_some_and(|g| {
                                row.meta
                                    .groups
                                    .get(depth + 1)
                                    .is_some_and(|nested| &nested.id == g)
                            })
                    })
                    .collect()
            } else {
                members
            };
            let node = group_list::group_frame(
                tab_row::row_id("history-group-block", &element_key),
                sidebar::GROUP_BORDER,
            )
            .flex_none()
            .min_w_0()
            .when(collapsed && shown.is_empty(), |frame| {
                scale_with_face(frame, &mut header)
            })
            .when(at_rest, |node| {
                node.child(group_list::group_box(fill, border, 1.))
            })
            .when(!at_rest, |node| node.hover(move |style| style.bg(fill)))
            .child(header)
            .when(!shown.is_empty(), |body| {
                let nested_first = shown[0].meta.groups.len() > depth + 1;
                let children = self.list(&shown, depth + 1, section, window, cx);
                body.child(
                    group_list::member_column(
                        (sidebar::GROUP_INDENT, sidebar::GROUP_INSET),
                        if nested_first { sidebar::row_gap() } else { 0. },
                        crate::sidebar::model::members_pad_bottom(children.len()),
                    )
                    .gap(px(sidebar::row_gap()))
                    .children(children),
                )
            });
            items.push(node.into_any_element());
        }
        items
    }

    fn tiles(&self, rows: &[Row<'_>], window: &mut Window, cx: &mut App) -> Vec<AnyElement> {
        if !crate::sidebar::pinned_shown() {
            return Vec::new();
        }
        let cells = snapshot_tile_cells(self.view, rows.iter().filter(|row| row.meta.tile), cx);
        let style = self.appearance;
        let p = &style.look.p;
        let count = cells.len();
        let (_, width) =
            pinned_grid::pin_grid(count, self.width - 2. * sidebar::INSET, style.balanced);
        let glass_group =
            pinned_grid_glass_group(&format!("history:{}:{}", self.view.profile, self.view.tab,));
        let mut tiles = Vec::with_capacity(count);
        for cell in cells {
            let (folder, members) = match cell {
                folders::TileCell::Tab(row) => {
                    let id = tab_row::row_id("history-snapshot-tile", &row.lane.id);
                    let active = self.selected == Some(row.lane.id.as_str());
                    let focus = keyboard_focus(&id, true, window, cx);
                    let face = tile(
                        self.view,
                        style,
                        row,
                        active,
                        id,
                        width,
                        glass_group,
                        window,
                        cx,
                    );
                    tiles.push(inspect_tab(
                        self.view, row, face, &focus, active, style, window, cx,
                    ));
                    continue;
                }
                folders::TileCell::Folder { folder, members } => (folder, members),
            };
            let name = folder_name(&folder.name);
            let id = tab_row::row_id("history-tile-folder", &folder.id);
            let focus = keyboard_focus(&id, true, window, cx);
            let active_member = members
                .iter()
                .find(|r| Some(r.lane.id.as_str()) == self.selected);
            let label = format!("{name} · {}", folders::plural_tabs(members.len()));
            let key = FolderKey::Tile(folder.id);
            let open = self.view.folder_open(&key, cx);
            let face = if let Some(member) = active_member.filter(|_| !open) {
                tile(
                    self.view,
                    style,
                    member,
                    true,
                    id,
                    width,
                    glass_group,
                    window,
                    cx,
                )
                .child(folders::folder_badge(p.text_secondary))
            } else {
                pinned_grid::folder_face(
                    id,
                    width,
                    &style.look,
                    style.tile_style,
                    glass_group,
                    open,
                    None,
                )
                .child(folder_mosaic(self.view, &members, folders::MOSAIC_CELL, p))
            };
            let face = keyboard_only(face, &focus)
                .when(focus.is_focused(window), |s| {
                    s.child(focus_ring(
                        p.form_accent,
                        sidebar::PINNED_TILE_RADIUS,
                        false,
                    ))
                })
                .a11y_button(label)
                .aria_expanded(open)
                .cursor_pointer()
                .map(|face| {
                    hover::attach_group(
                        face,
                        self.view,
                        style,
                        &members[0].meta.window,
                        key,
                        name.into(),
                        cx,
                    )
                });
            tiles.push(face.into_any_element());
        }
        tiles
    }
}

fn folder_mosaic(
    view: &TimelineView,
    members: &[&Row<'_>],
    icon_size: f32,
    p: &Palette,
) -> AnyElement {
    folders::mosaic(members, icon_size, |row| {
        view.favicon(row.visit, icon_size, p)
    })
}

fn snapshot_tile_cells<'row, 'data>(
    view: &TimelineView,
    rows: impl IntoIterator<Item = &'row Row<'data>>,
    cx: &App,
) -> Vec<folders::TileCell<&'row Row<'data>, ardia_state::history::HistoryTileFolder>> {
    let mut cells = Vec::new();
    for cell in folders::ordered_tile_cells(
        rows,
        |row| row.meta.tile_folder.as_ref(),
        |folder| folder.id.as_str(),
    ) {
        let shown = match &cell {
            folders::TileCell::Folder { folder, members }
                if view.folder_open(&FolderKey::Tile(folder.id.clone()), cx) =>
            {
                Some(members.clone())
            }
            _ => None,
        };
        cells.push(cell);
        cells.extend(shown.into_iter().flatten().map(folders::TileCell::Tab));
    }
    cells
}

fn tab(
    view: &TimelineView,
    style: &SnapshotAppearance,
    row: &Row<'_>,
    selected: Option<&str>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let p = &style.look.p;
    let active = Some(row.lane.id.as_str()) == selected;
    let title = SharedString::from(row.visit.title.clone());
    let id = tab_row::row_id("history-snapshot-tab", &row.lane.id);
    let focus = keyboard_focus(&id, true, window, cx);
    let asleep = row.meta.asleep == Some(true);
    let fill = style.row_fill[active as usize];
    let glow = if fill.glow {
        style.row_glow.clone()
    } else {
        Vec::new()
    };
    let face = tab_row::paint_row(tab_row::row_frame(id, 0.), fill, glow, true, None)
        .child(
            div()
                .flex_none()
                .when(asleep && style.fade_unloaded, |s| {
                    s.opacity(row_look::SLEEPING_ICON_OPACITY)
                })
                .child(view.favicon(row.visit, style.icon_size, p)),
        )
        .child(tab_row::row_title(
            title,
            style.row_ink[active as usize],
            style.text_size,
            style
                .look
                .points(if style.tile_style.quiet { 17. } else { 18. }),
            asleep && style.dim_sleeping,
        ))
        .when(
            row.meta.groups.is_empty() && row.meta.grouped_at_visit == Some(true),
            |s| s.child(icon(Icon::Folder, 11., p.text_secondary)),
        );
    inspect_tab(view, row, face, &focus, active, style, window, cx)
}

fn icon_theme(
    icon: &Favicon,
    view: &TimelineView,
    window: &mut Window,
    cx: &mut App,
) -> ardia_theme::IconTheme {
    let (Favicon::Image(image) | Favicon::Template { image, .. }) = icon else {
        return ardia_theme::IconTheme::Default;
    };
    *window
        .use_keyed_state(("history-tile-icon-theme", image.id()), cx, |_, _| {
            view.host.icon_theme_of(image.bytes())
        })
        .read(cx)
}

#[allow(clippy::too_many_arguments)]
fn tile(
    view: &TimelineView,
    style: &SnapshotAppearance,
    row: &Row<'_>,
    active: bool,
    id: gpui::ElementId,
    width: f32,
    glass_group: u64,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Stateful<gpui::Div> {
    let asleep = row.meta.asleep == Some(true);
    let bare = asleep && style.bare_unloaded;
    let icon = view.icon(row.visit, &style.look.p);
    let theme = if active && !style.tile_style.quiet {
        icon_theme(&icon, view, window, cx)
    } else {
        ardia_theme::IconTheme::Default
    };
    let selection = (active && !style.tile_style.quiet)
        .then(|| pinned_grid::selected_face(theme, &style.look, style.tile_style.mode));
    let backdrop = pinned_grid::selected_backdrop(
        view.host.as_ref(),
        &icon,
        selection,
        theme,
        &style.look,
        style.tile_style.mode,
        width,
    );
    let glyph = if style.letters {
        pinned_grid::letter_face(
            &style.look,
            style.tile_style.tokens,
            crate::sidebar::tile_letters::tile_letter_of(&row.visit.url, &row.visit.title),
            width,
            active,
            asleep,
        )
    } else {
        let side = style.look.icon_points(16.);
        div()
            .relative()
            .when(asleep && (style.fade_unloaded || bare), |d| {
                d.opacity(row_look::SLEEPING_ICON_OPACITY)
            })
            .child(render_favicon(&icon, side, &style.look.p))
            .into_any_element()
    };
    pinned_grid::tile_face(
        id,
        width,
        &style.look,
        style.tile_style,
        pinned_grid::TileState {
            seat: None,
            active,
            selected: false,
            bare,
            hover: None,
            selection,
            theme,
            glass_group,
            backdrop,
        },
    )
    .child(div().relative().child(glyph))
}

#[allow(clippy::too_many_arguments)]
fn inspect_tab(
    view: &TimelineView,
    row: &Row<'_>,
    face: gpui::Stateful<gpui::Div>,
    focus: &gpui::FocusHandle,
    active: bool,
    style: &SnapshotAppearance,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let choose = view.clone();
    let key = row.lane.id.clone();
    let radius = if row.meta.tile {
        sidebar::PINNED_TILE_RADIUS
    } else {
        row_look::chrome_radius()
    };
    let face = keyboard_only(face, focus)
        .when(focus.is_focused(window), |s| {
            s.child(focus_ring(style.look.p.form_accent, radius, false))
        })
        .a11y_button(row.accessible_title())
        .aria_selected(active)
        .cursor_pointer()
        .on_click(move |_, _, cx| choose.inspect_snapshot(key.clone(), cx));
    hover::attach(face, view, style, row, cx).into_any_element()
}
