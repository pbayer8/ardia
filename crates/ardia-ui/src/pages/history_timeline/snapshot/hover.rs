use super::{
    FolderKey, Row, SnapshotAppearance, TimelineView,
    restore::{Destination, Selection},
};
use crate::look::Look;
use crate::primitives::controls::tooltip;
use crate::primitives::favicon::Favicon;
use crate::primitives::icons::Icon;
use crate::sidebar::hover_card;
use ardia_theme::motion::HOVER_CARD_DELAY_MS;
use gpui::{
    App, Context, IntoElement, ParentElement, Render, SharedString, Window, div, prelude::*,
};
use std::time::Duration;

#[derive(Clone)]
enum Target {
    Tab(String),
    Folder(FolderKey, SharedString),
}

pub(super) fn attach(
    face: gpui::Stateful<gpui::Div>,
    view: &TimelineView,
    style: &SnapshotAppearance,
    row: &Row<'_>,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    attach_card(
        face.debug_selector(|| format!("history-snapshot-tab-face:{}", row.lane.id)),
        view,
        style,
        &row.meta.window,
        Target::Tab(row.lane.id.clone()),
        row.accessible_title(),
        cx,
    )
}

pub(super) fn attach_group(
    face: gpui::Stateful<gpui::Div>,
    view: &TimelineView,
    style: &SnapshotAppearance,
    recorded_window: &str,
    key: FolderKey,
    title: SharedString,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let (kind, id) = match &key {
        FolderKey::Tile(id) => ("tile", id),
        FolderKey::Group(id) => ("group", id),
    };
    let face = face
        .debug_selector(|| format!("history-snapshot-{kind}-face:{id}"))
        .on_click(view.toggle_folder(key.clone()));
    attach_card(
        face,
        view,
        style,
        recorded_window,
        Target::Folder(key, title.clone()),
        title,
        cx,
    )
}

fn attach_card(
    face: gpui::Stateful<gpui::Div>,
    view: &TimelineView,
    style: &SnapshotAppearance,
    recorded_window: &str,
    target: Target,
    label: SharedString,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let state = view.host.store().snapshot();
    let Some(selection) =
        Selection::new(view, recorded_window, cx).filter(|_| state.settings.show_tab_hover_menu)
    else {
        return face.tooltip(tooltip(label, &style.look.p));
    };
    let card = Card {
        view: view.clone(),
        look: style.look.surface().clone(),
        target,
        selection,
        full_url: state.settings.show_full_url_in_tab_hover_menu,
        dismissed: false,
    };
    face.hoverable_tooltip(move |_, cx| cx.new(|_| card.clone()).into())
        .tooltip_show_delay(Duration::from_millis(HOVER_CARD_DELAY_MS))
}

#[derive(Clone)]
struct Card {
    view: TimelineView,
    look: Look,
    target: Target,
    selection: Selection,
    full_url: bool,
    dismissed: bool,
}

impl Render for Card {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.view.ui.read(cx);
        if self.dismissed || ui.pending_restore.is_some() || ui.playhead != self.selection.at {
            return div();
        }
        let (favicon, title, url, key, label, can_restore) = match &self.target {
            Target::Tab(lane) => {
                let Some(row) = self.selection.tab(lane) else {
                    return div();
                };
                (
                    self.view.icon(row.visit, &self.look.p),
                    row.visit.title.clone().into(),
                    row.visit.url.as_str(),
                    "put-back",
                    "Put back",
                    row.can_restore(),
                )
            }
            Target::Folder(key, title) => (
                Favicon::Glyph(Icon::Folder),
                title.clone(),
                "",
                "put-back-group",
                "Put back group",
                self.selection.restorable_rows(Some(key)).next().is_some(),
            ),
        };
        let put_back = hover_card::card_action(
            &self.look,
            key,
            Icon::Undo,
            label,
            false,
            cx.listener(|card, _, window, cx| {
                card.dismissed = true;
                let (tabs, metric) = match &card.target {
                    Target::Tab(lane) => (
                        card.selection
                            .tab(lane)
                            .filter(|row| row.can_restore())
                            .map(|row| row.restore_tab())
                            .into_iter()
                            .collect(),
                        "history_time_machine_tabs_put_back",
                    ),
                    Target::Folder(folder, _) => (
                        card.selection.tabs(Some(folder)),
                        "history_time_machine_groups_put_back",
                    ),
                };
                if Destination::of(&card.view).restore(
                    &card.view.ui,
                    card.view.host.as_ref(),
                    card.selection.at,
                    tabs,
                    false,
                    cx,
                ) {
                    ardia_telemetry::counts::count(metric);
                }
                window.refresh();
                cx.notify();
                cx.stop_propagation();
            }),
        );
        let inspect = hover_card::card_action(
            &self.look,
            "view-in-timeline",
            Icon::History,
            "View in timeline",
            false,
            cx.listener(|card, _, _, cx| {
                card.dismissed = true;
                match &card.target {
                    Target::Tab(lane) => card.view.inspect_snapshot(lane.clone(), cx),
                    Target::Folder(folder, _) => {
                        card.selection.inspect_folder(folder, &card.view, cx);
                    }
                }
                cx.notify();
                cx.stop_propagation();
            }),
        );
        div().occlude().child(hover_card::tab_card_body(
            &self.look,
            &favicon,
            hover_card::card_title(title, &self.look),
            url,
            self.full_url,
            None,
            if can_restore {
                vec![put_back, inspect]
            } else {
                vec![inspect]
            },
        ))
    }
}
