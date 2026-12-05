use super::{Row, SnapshotAppearance, TimelineView, Visit};
use crate::look::Look;
use crate::primitives::controls::tooltip;
use crate::primitives::icons::Icon;
use crate::sidebar::hover_card;
use ardia_state::history::TabPlacement;
use ardia_state::windows::WindowKind;
use ardia_state::{Action, TabId, WindowId};
use ardia_theme::motion::HOVER_CARD_DELAY_MS;
use gpui::{App, Context, IntoElement, ParentElement, Render, Window, canvas, div, prelude::*};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

pub(super) fn attach(
    face: gpui::Stateful<gpui::Div>,
    view: &TimelineView,
    style: &SnapshotAppearance,
    row: &Row<'_>,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let state = view.host.store().snapshot();
    if !state.settings.show_tab_hover_menu {
        return face.tooltip(tooltip(row.accessible_title(), &style.look.p));
    }
    let meta = row.meta;
    let source = Rc::new(Cell::new(None));
    let card = Card {
        view: view.clone(),
        look: style.look.surface().clone(),
        lane: row.lane.id.clone(),
        at: view.ui.read(cx).playhead,
        visit: row.visit.clone(),
        source: source.clone(),
        top: style.top,
        placement: TabPlacement {
            window: WindowId::from(meta.window.as_str()),
            active: meta.active,
            asleep: meta.asleep,
            pinned: meta.pinned,
            tile: meta.tile,
            groups: meta.groups.clone(),
            tile_folder: meta.tile_folder.clone(),
            order: meta.order,
        },
        full_url: state.settings.show_full_url_in_tab_hover_menu,
        dismissed: false,
    };
    face.debug_selector(|| format!("history-snapshot-tab-face:{}", row.lane.id))
        .child(
            canvas(
                move |bounds, window, _| {
                    source.set(Some(bounds.intersect(&window.content_mask().bounds)));
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .hoverable_tooltip(move |_, cx| cx.new(|_| card.clone()).into())
        .tooltip_show_delay(Duration::from_millis(HOVER_CARD_DELAY_MS))
}

#[derive(Clone)]
struct Card {
    view: TimelineView,
    look: Look,
    lane: String,
    at: i64,
    visit: Visit,
    source: hover_card::TabAnchor,
    top: bool,
    placement: TabPlacement,
    full_url: bool,
    dismissed: bool,
}

pub(super) struct RestoredTab {
    pub(super) window: WindowId,
    pub(super) tab: TabId,
    pub(super) existing: bool,
}

impl Card {
    fn put_back(&self, cx: &mut App) -> Option<RestoredTab> {
        let host = self.view.host.as_ref();
        let state = host.store().snapshot();
        let window = [&self.placement.window, &self.view.window]
            .into_iter()
            .find(|id| {
                state
                    .windows
                    .get(*id)
                    .is_some_and(|w| w.kind == WindowKind::Main)
            })
            .or_else(|| state.main_window_for(Some(&self.view.profile)))?
            .clone();
        let key = (window.clone(), self.lane.clone(), self.visit.at);
        let source = self
            .view
            .ui
            .read(cx)
            .restored_tabs
            .get(&key)
            .cloned()
            .or_else(|| {
                let (id, generation) = self.lane.strip_prefix("tab:")?.rsplit_once(':')?;
                Some((TabId::from(id), generation.parse().ok()?))
            });
        let tab = host.dispatch_for_tab(Action::PutBackHistoryTab {
            window: window.clone(),
            profile: self.view.profile.clone(),
            source,
            url: self.visit.url.clone(),
            title: self.visit.title.clone(),
            favicon: self.visit.favicon.clone(),
            placement: Box::new(self.placement.clone()),
        })?;
        let existing = state.tabs.contains_key(&tab);
        if !existing
            && let Some(generation) = host
                .store()
                .read(|s| s.tabs.get(&tab).map(|t| t.profile_generation))
        {
            self.view.ui.update(cx, |ui, _| {
                ui.restored_tabs.insert(key, (tab.clone(), generation));
            });
        }
        Some(RestoredTab {
            window,
            tab,
            existing,
        })
    }
}

impl Render for Card {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.dismissed || self.view.ui.read(cx).playhead != self.at {
            return div();
        }
        let put_back = hover_card::card_action(
            &self.look,
            "put-back",
            Icon::Undo,
            "Put back",
            false,
            cx.listener(|card, _, window, cx| {
                card.dismissed = true;
                ardia_telemetry::counts::count("history_time_machine_tabs_put_back");
                if let Some(restored) = card.put_back(cx)
                    && let Some(source) = card.source.get()
                {
                    let anchor =
                        (restored.window == card.view.window && !cx.reduce_motion()).then(|| {
                            hover_card::request_anchor(
                                restored.window.as_str(),
                                restored.tab,
                                card.top,
                            )
                        });
                    super::super::feedback::Feedback::show(
                        &card.view,
                        &card.visit,
                        source,
                        anchor,
                        restored.existing,
                        if card.top {
                            !card.placement.pinned
                                && source.size.width
                                    >= crate::scale::px(
                                        crate::sidebar::strip_layout::TITLE_MIN_CHIP,
                                    )
                        } else {
                            !card.placement.tile
                        },
                        cx,
                    );
                    window.refresh();
                }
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
                card.view.inspect_snapshot(card.lane.clone(), cx);
                cx.notify();
                cx.stop_propagation();
            }),
        );
        div().occlude().child(hover_card::tab_card_body(
            &self.look,
            &self.view.icon(&self.visit, &self.look.p),
            hover_card::card_title(self.visit.title.clone().into(), &self.look),
            &self.visit.url,
            self.full_url,
            None,
            vec![put_back, inspect],
        ))
    }
}
