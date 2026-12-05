use std::collections::{HashMap, HashSet};

use ardia_state::groups::GroupColor;
use ardia_state::settings::TabStripMode;
use ardia_state::{GroupId, TabId};
use gpui::{
    AnyElement, App, IntoElement, ParentElement, SharedString, Styled, Window, div, prelude::*,
};

use super::{FolderKey, Row, SnapshotAppearance, TimelineView, snapshot_tile_cells};
use crate::primitives::a11y::Accessible;
use crate::primitives::controls::keyboard_focus;
use crate::primitives::glass_states::{GlassBacking, GlassStates};
use crate::primitives::icons::{Icon, icon};
use crate::scale::px;
use crate::sidebar::strip_layout::*;
use crate::sidebar::tab_strip::faces::{self, GroupFace};
use crate::sidebar::{folders, strip_modes, tab_row, tab_strip};

fn recorded_group(name: &str, color: Option<GroupColor>, window: &Window) -> GroupFace {
    let name = if name.trim().is_empty() {
        "Tab group"
    } else {
        name
    };
    GroupFace::new(
        name.to_owned(),
        color,
        Some(faces::measured_width(name, 12., window)),
    )
}

pub(super) fn render(
    view: &TimelineView,
    appearance: &SnapshotAppearance,
    rows: &[Row<'_>],
    selected: Option<&str>,
    available_width: f32,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let p = &appearance.look.p;
    let inner_inset = if appearance.floating {
        tab_strip::PEEK_PAD
    } else {
        FLARE
    };
    let width = (available_width - 2. * inner_inset).max(1.);
    let mut strip = div()
        .id("history-snapshot-top-strip")
        .track_scroll(&view.ui.read(cx).snapshot_scroll)
        .debug_selector(|| "history-snapshot-top-strip".into())
        .relative()
        .flex_1()
        .min_w_0()
        .h(px(STRIP_HEIGHT))
        .px(px(inner_inset))
        .overflow_x_scroll()
        .flex();
    if rows.is_empty() {
        return strip
            .items_center()
            .child(
                div()
                    .truncate()
                    .text_size(px(11.))
                    .text_color(p.text_secondary)
                    .child("No tab layout recorded at this time"),
            )
            .into_any_element();
    }
    let mut entries = Vec::new();
    let mut dock = Vec::new();
    let mut by_id = HashMap::new();
    let mut groups = HashMap::<GroupId, (usize, GroupFace)>::new();
    let mut nested = HashMap::<GroupId, GroupFace>::new();
    let mut dock_folders = HashMap::new();
    for cell in snapshot_tile_cells(view, rows.iter().filter(|row| row.meta.pinned), cx) {
        match cell {
            folders::TileCell::Tab(row) => dock.push(TabId::from(row.lane.id.clone())),
            folders::TileCell::Folder { folder, members } => {
                let id = TabId::from(format!("history-dock-folder:{}", folder.id));
                dock.push(id.clone());
                dock_folders.insert(id, (folder, members));
            }
        }
    }
    let mut icons = Vec::new();
    for row in rows {
        let id = TabId::from(row.lane.id.clone());
        by_id.insert(id.clone(), row);
        if row.meta.pinned {
            continue;
        }
        icons.push((
            id.clone(),
            row.visit
                .favicon
                .clone()
                .unwrap_or_else(|| super::super::host_label(&row.visit.url)),
        ));
        if let Some(root) = row.meta.groups.first() {
            let key = root.id.as_str();
            let group = GroupId::from(key);
            let record = groups.entry(group.clone()).or_insert_with(|| {
                let collapsed = !view.folder_open(&FolderKey::Group(root.id.clone()), cx);
                let index = entries.len();
                entries.push(Entry::Group {
                    id: group.clone(),
                    collapsed,
                    members: Vec::new(),
                });
                let color = root.color.as_deref().and_then(GroupColor::from_key);
                (index, recorded_group(&root.name, color, window))
            });
            if let Entry::Group { members, .. } = &mut entries[record.0] {
                members.push(Member::Tab(id));
            }
        } else {
            entries.push(Entry::Member(Member::Tab(id)));
        }
    }
    for entry in &mut entries {
        if let Entry::Group {
            collapsed, members, ..
        } = entry
        {
            let tabs = std::mem::take(members)
                .into_iter()
                .flat_map(|member| member.tabs());
            *members =
                strip_folder_members(view, tabs, &by_id, 1, !*collapsed, &mut nested, window, cx);
        }
    }
    if !dock.is_empty() {
        entries.insert(0, Entry::Dock(dock));
    }
    let selected_id = TabId::from(selected.unwrap_or(""));
    let settings = view.host.store().snapshot();
    let even = ardia_state::strip_mode::strip_mode_of(&settings, view.window.as_str())
        != TabStripMode::Classic;
    let titles: HashSet<_> = needing_titles(&icons).into_iter().collect();
    let needs_title = |id: &TabId| even || titles.contains(id);
    let measures = Measures {
        group_chip: &|id| groups[id].1.header_width(),
        folder_chip: &|id| nested[id].folder_width(),
        needs_title: &needs_title,
        new_tab_room: 0.,
    };
    let fit = if even {
        strip_modes::EVEN_FIT
    } else {
        strip_fit(&entries, &selected_id, width, &measures)
    };
    let layout = layout_strip(&entries, &selected_id, width, &measures, fit, None);
    let chip_width = |id: &TabId| layout.tab_width(id, &selected_id, &needs_title);
    strip = strip.items_start().gap(px(GAP));
    for entry in entries {
        match entry {
            Entry::Dock(ids) => {
                let mut tiles = faces::dock(ids.len(), &appearance.look, p, GlassBacking::Native);
                for id in ids {
                    let folder = dock_folders.get(&id);
                    let row = folder.map_or_else(|| by_id[&id], |(_, members)| members[0]);
                    let active = folder.map_or(id == selected_id, |(_, members)| {
                        members.iter().any(|r| r.lane.id == selected_id.as_str())
                    });
                    let key = tab_row::row_id("history-strip-dock", id.as_str());
                    let focus = keyboard_focus(&key, true, window, cx);
                    let title = folder.map_or_else(
                        || row.accessible_title(),
                        |(folder, members)| {
                            format!(
                                "{} · {}",
                                folders::folder_name(&folder.name),
                                folders::plural_tabs(members.len()),
                            )
                            .into()
                        },
                    );
                    let selected = active && folder.is_none();
                    let setting = settings.settings.shown_selected_top_app();
                    let outline = setting == ardia_state::settings::SelectedTopApp::Outline;
                    let group = SharedString::from(format!("history-strip-pin:{id}"));
                    let states = if folder.is_some() {
                        GlassStates::ROW
                    } else {
                        tab_strip::dock_face_glass(selected, outline)
                    };
                    let favicon = view.icon(row.visit, p);
                    let theme = if selected && appearance.look.glass {
                        super::icon_theme(&favicon, view, window, cx)
                    } else {
                        ardia_theme::IconTheme::Default
                    };
                    let mut face = faces::dock_face(
                        key,
                        group,
                        selected,
                        states,
                        &appearance.look,
                        p,
                        GlassBacking::Native,
                    )
                    .track_focus(&focus)
                    .a11y_button(title)
                    .aria_selected(active)
                    .cursor_pointer()
                    .when(selected && appearance.look.glass, |s| {
                        s.children(tab_strip::dock_ring(
                            setting,
                            theme,
                            crate::sidebar::pinned_grid::selected_face(
                                theme,
                                &appearance.look,
                                setting,
                            ),
                            p.dark,
                        ))
                    });
                    if let Some((folder, members)) = folder {
                        let key = FolderKey::Tile(folder.id.clone());
                        face = face
                            .aria_expanded(view.folder_open(&key, cx))
                            .child(faces::mosaic(members.iter().map(|r| {
                                view.favicon(r.visit, tab_strip::STRIP_MOSAIC_CELL, p)
                            })))
                            .map(|face| {
                                super::hover::attach_group(
                                    face,
                                    view,
                                    appearance,
                                    &row.meta.window,
                                    key,
                                    folders::folder_name(&folder.name).into(),
                                    cx,
                                )
                            });
                    } else {
                        let choose = view.clone();
                        let target = row.lane.id.clone();
                        face = super::hover::attach(face, view, appearance, row, cx)
                            .on_click(move |_, _, cx| choose.inspect_snapshot(target.clone(), cx));
                        if appearance.letters && row.meta.tile {
                            let alpha = if selected {
                                appearance.tile_style.tokens.quiet_active_text
                            } else {
                                appearance.tile_style.tokens.quiet_text
                            };
                            face = face.child(faces::dock_letter(
                                crate::sidebar::tile_letters::tile_letter_of(
                                    &row.visit.url,
                                    &row.visit.title,
                                ),
                                p.text_tab.opacity(alpha),
                            ));
                        } else {
                            face = face.child(crate::primitives::favicon::render_favicon(
                                &favicon, FAVICON, p,
                            ));
                        }
                    }
                    tiles = tiles.child(faces::dock_cell().child(face));
                }
                strip = strip.child(tiles);
            }
            Entry::Member(Member::Tab(id)) => {
                strip = strip.child(tab(
                    view,
                    appearance,
                    by_id[&id],
                    chip_width(&id),
                    id == selected_id,
                    window,
                    cx,
                ));
            }
            Entry::Group {
                id,
                collapsed,
                members,
            } => {
                let face = &groups[&id].1;
                let header = face.header_width();
                let widths: Vec<_> = members
                    .iter()
                    .map(|member| member_width(member, layout.widths, &selected_id, &measures))
                    .collect();
                let shown = members.iter().position(|member| member.holds(&selected_id));
                let layout = group_layout(header, &widths, !collapsed, shown);
                let hover_group = SharedString::from(format!("history-strip-group-chip:{id}"));
                let key = tab_row::row_id("history-strip-group", id.as_str());
                let focus = keyboard_focus(&key, true, window, cx);
                let glyph = faces::folder_icon(
                    tab_row::row_id("history-strip-folder-art", id.as_str()),
                    !collapsed,
                    face.color,
                    appearance.folder_style,
                    &appearance.look,
                );
                let tray = face.tray(layout.width, hover_group.clone(), p);
                let mut heading = face
                    .header(key, hover_group, header, shown.is_some(), glyph, p)
                    .a11y_button(face.name.clone())
                    .aria_expanded(!collapsed)
                    .track_focus(&focus)
                    .cursor_pointer()
                    .map(|heading| {
                        super::hover::attach_group(
                            heading,
                            view,
                            appearance,
                            &rows[0].meta.window,
                            FolderKey::Group(id.to_string()),
                            face.name.clone(),
                            cx,
                        )
                    });
                let mut group = div()
                    .relative()
                    .flex_none()
                    .w(px(layout.width))
                    .h(px(STRIP_HEIGHT))
                    .ml(px(GROUP_MARGIN_LEFT))
                    .mr(px(GROUP_MARGIN_RIGHT))
                    .when(collapsed && shown.is_none(), |frame| {
                        super::scale_with_face(frame, &mut heading)
                    })
                    .child(tray)
                    .child(heading);
                for (i, member) in members.iter().enumerate() {
                    if collapsed && Some(i) != shown {
                        continue;
                    }
                    let x = header + MEMBERS_INSET + if collapsed { 0. } else { layout.offsets[i] };
                    let chip = match member {
                        Member::Tab(id) => tab(
                            view,
                            appearance,
                            by_id[id],
                            widths[i],
                            id == &selected_id,
                            window,
                            cx,
                        ),
                        Member::Folder { id, tabs } => {
                            let current = tabs.contains(&selected_id).then(|| {
                                tab(
                                    view,
                                    appearance,
                                    by_id[&selected_id],
                                    chip_width(&selected_id),
                                    true,
                                    window,
                                    cx,
                                )
                            });
                            inner_folder(
                                view,
                                appearance,
                                id,
                                &nested[id],
                                &rows[0].meta.window,
                                current,
                                widths[i],
                                window,
                                cx,
                            )
                        }
                        Member::Split { .. } => continue,
                    };
                    group = group.child(div().absolute().left(px(x)).top_0().child(chip));
                }
                if !collapsed {
                    group = group.child(faces::header_divider(header, faces::group_divider(p)));
                }
                strip = strip.child(group);
            }
            Entry::Member(_) => {}
        }
    }
    strip.into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn strip_folder_members(
    view: &TimelineView,
    tabs: impl IntoIterator<Item = TabId>,
    rows: &HashMap<TabId, &Row<'_>>,
    depth: usize,
    show_expanded: bool,
    faces: &mut HashMap<GroupId, GroupFace>,
    window: &Window,
    cx: &App,
) -> Vec<Member> {
    let mut members = Vec::new();
    let mut index = HashMap::new();
    for tab in tabs {
        let Some(folder) = rows[&tab].meta.groups.get(depth) else {
            members.push(Member::Tab(tab));
            continue;
        };
        let id = GroupId::from(folder.id.as_str());
        let i = *index.entry(id.clone()).or_insert_with(|| {
            faces.entry(id.clone()).or_insert_with(|| {
                let color = folder.color.as_deref().and_then(GroupColor::from_key);
                recorded_group(&folder.name, color, window)
            });
            let i = members.len();
            members.push(Member::Folder {
                id,
                tabs: Vec::new(),
            });
            i
        });
        if let Member::Folder { tabs, .. } = &mut members[i] {
            tabs.push(tab);
        }
    }
    let mut visible = Vec::new();
    for member in members {
        match member {
            Member::Folder { id, tabs }
                if show_expanded && view.folder_open(&FolderKey::Group(id.to_string()), cx) =>
            {
                visible.push(Member::Folder {
                    id,
                    tabs: Vec::new(),
                });
                visible.extend(strip_folder_members(
                    view,
                    tabs,
                    rows,
                    depth + 1,
                    true,
                    faces,
                    window,
                    cx,
                ));
            }
            member => visible.push(member),
        }
    }
    visible
}

#[allow(clippy::too_many_arguments)]
fn inner_folder(
    view: &TimelineView,
    style: &SnapshotAppearance,
    id: &GroupId,
    face: &GroupFace,
    recorded_window: &str,
    active: Option<AnyElement>,
    width: f32,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let p = &style.look.p;
    let key = tab_row::row_id("history-strip-inner-folder", id.as_str());
    let focus = keyboard_focus(&key, true, window, cx);
    let folder = FolderKey::Group(id.to_string());
    let open = view.folder_open(&folder, cx);
    div()
        .relative()
        .flex_none()
        .w(px(width))
        .h(px(STRIP_HEIGHT))
        .child(
            face.folder(
                key,
                active.is_some(),
                faces::folder_icon(
                    tab_row::row_id("history-strip-folder-art", id.as_str()),
                    open,
                    face.color,
                    style.folder_style,
                    &style.look,
                ),
                p,
            )
            .track_focus(&focus)
            .a11y_button(face.name.clone())
            .aria_expanded(open)
            .cursor_pointer()
            .map(|header| {
                super::hover::attach_group(
                    header,
                    view,
                    style,
                    recorded_window,
                    folder,
                    face.name.clone(),
                    cx,
                )
            }),
        )
        .when_some(active, |s, chip| {
            s.child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(face.folder_width() + MEMBERS_INSET))
                    .child(chip),
            )
        })
        .into_any_element()
}

fn tab(
    view: &TimelineView,
    style: &SnapshotAppearance,
    row: &Row<'_>,
    width: f32,
    active: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let p = if active {
        &style.look.surface().p
    } else {
        &style.look.p
    };
    let compact = !active && width < TITLE_MIN_CHIP;
    let grouped = row.meta.groups.is_empty() && row.meta.grouped_at_visit == Some(true);
    let key = tab_row::row_id("history-strip-tab", &row.lane.id);
    let focus = keyboard_focus(&key, true, window, cx);
    let title = SharedString::from(row.visit.title.clone());
    let choose = view.clone();
    let target = row.lane.id.clone();
    let item = tab_strip::item_row(
        p,
        SharedString::from(format!("history-strip-tab:{}", row.lane.id)),
        !active,
        compact.then_some((width - FAVICON) / 2.),
    )
    .track_focus(&focus)
    .a11y_button(row.accessible_title())
    .aria_selected(active)
    .cursor_pointer()
    .child(
        div()
            .relative()
            .flex_none()
            .child(view.favicon(row.visit, FAVICON, p))
            .when(grouped && compact, |s| {
                s.child(
                    div()
                        .absolute()
                        .bottom(px(-3.))
                        .right(px(-3.))
                        .size(px(10.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(p.card)
                        .rounded(px(2.))
                        .child(icon(Icon::Folder, 8., p.text_secondary)),
                )
            }),
    )
    .when(!compact, |s| {
        s.child(faces::tab_title(
            title,
            if active {
                p.tab_selected_text
            } else {
                p.text_tab
            },
            width,
        ))
    })
    .when(grouped && !compact, |s| {
        s.child(
            div()
                .flex_none()
                .ml(px(3.))
                .child(icon(Icon::Folder, 10., p.text_secondary)),
        )
    })
    .on_click(move |_, _, cx| choose.inspect_snapshot(target.clone(), cx));
    let mut item = super::hover::attach(item, view, style, row, cx);
    div()
        .relative()
        .flex_none()
        .w(px(width))
        .h(px(STRIP_HEIGHT))
        .map(|frame| super::scale_with_face(frame, &mut item))
        .when(active, |s| {
            s.child(tab_strip::strip_selection(p, width, None, style.floating))
        })
        .child(item)
        .into_any_element()
}
