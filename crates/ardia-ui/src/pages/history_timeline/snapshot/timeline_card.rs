use super::restore::Destination;
use super::{Lane, Row, Snapshot, TimelineView};
use crate::look::Look;
use crate::pages::history_timeline_model::Visit;
use crate::primitives::favicon::Favicon;
use crate::primitives::icons::Icon;
use crate::primitives::tokens::{line_height, space, type_size};
use crate::scale::px;
use crate::sidebar::hover_card;
use ardia_state::actions::HistoryRestoreTab;
use gpui::{
    AnyView, App, Context, IntoElement, ParentElement, Pixels, Render, SharedString, Styled,
    Window, canvas, div, point, prelude::*,
};

struct TimelineTabCard {
    view: TimelineView,
    look: Look,
    lane: String,
    at: i64,
    playhead: i64,
    icon: Favicon,
    tab: HistoryRestoreTab,
    timing: SharedString,
    full_url: bool,
    can_reveal: bool,
    dismissed: bool,
}

fn reveal_time(lane: &Lane, playhead: i64, hovered: i64) -> Option<i64> {
    [playhead, hovered]
        .into_iter()
        .find(|&at| Row::at(lane, at).is_some())
        .or_else(|| {
            let first_visit = lane.visits.first()?.at.max(lane.start);
            lane.placements()
                .iter()
                .filter_map(|(at, placement)| placement.as_ref().map(|_| (*at).max(first_visit)))
                .filter(|&at| Row::at(lane, at).is_some())
                .min_by_key(|at| at.abs_diff(hovered))
        })
}

impl TimelineView {
    pub(in crate::pages::history_timeline) fn timeline_tab_card(
        &self,
        look: &Look,
        lane: &Lane,
        visit: &Visit,
        at: i64,
        timing: SharedString,
        cx: &mut App,
    ) -> AnyView {
        let playhead = self.ui.read(cx).playhead;
        let unplaced = Snapshot {
            window: self.window.to_string(),
            ..Default::default()
        };
        let row = Row {
            lane,
            visit,
            meta: lane.snapshot_at(at).unwrap_or(&unplaced),
        };
        cx.new(|_| TimelineTabCard {
            view: self.clone(),
            look: look.clone(),
            lane: lane.id.clone(),
            at,
            playhead,
            icon: self.icon(visit, &look.p),
            tab: row.restore_tab(),
            timing,
            full_url: self
                .host
                .store()
                .snapshot()
                .settings
                .show_full_url_in_tab_hover_menu,
            can_reveal: reveal_time(lane, playhead, at).is_some(),
            dismissed: false,
        })
        .into()
    }

    fn reveal_snapshot_tab(&self, id: &str, hovered: i64, cx: &mut App) {
        self.ui.update(cx, |ui, cx| {
            let Some(day) = ui.graph_slice.clone() else {
                return;
            };
            let Some(index) = day.lanes.iter().position(|lane| lane.id == id) else {
                return;
            };
            let lane = &day.lanes[index];
            let Some(at) = reveal_time(lane, ui.playhead, hovered) else {
                return;
            };
            if at != ui.playhead {
                ui.seek(at, cx);
            }
            let at = ui.playhead;
            let Some(row) = Row::at(lane, at) else { return };
            ui.snapshot_window = Some(row.meta.window.clone());
            ui.reveal_snapshot_lane = Some(id.to_owned());
            ui.graph.update(cx, |graph, cx| {
                graph.reveal_snapshot_parents(&day, index, at);
                graph.highlight_snapshot_tab(id.to_owned(), at);
                cx.notify();
            });
            cx.notify();
        });
    }
}

impl Render for TimelineTabCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.view.ui.read(cx);
        if self.dismissed || ui.pending_restore.is_some() || ui.playhead != self.playhead {
            return div().into_any_element();
        }
        let mut actions = Vec::new();
        if HistoryRestoreTab::can_restore_url(&self.tab.url) {
            actions.push(hover_card::card_action(
                &self.look,
                "put-back",
                Icon::Undo,
                "Put back",
                false,
                cx.listener(|card, _, window, cx| {
                    card.dismissed = true;
                    if Destination::of(&card.view).put_back(
                        &card.view.ui,
                        card.view.host.as_ref(),
                        card.playhead,
                        vec![card.tab.clone()],
                        cx,
                    ) {
                        card.view.ui.read(cx).graph.clone().update(cx, |graph, cx| {
                            graph.highlight_timeline_tab(card.lane.clone(), card.at);
                            cx.notify();
                        });
                        ardia_telemetry::counts::count("history_time_machine_tabs_put_back");
                    }
                    window.refresh();
                    cx.notify();
                    cx.stop_propagation();
                }),
            ));
        }
        if self.can_reveal {
            actions.push(hover_card::card_action(
                &self.look,
                "view-in-tab-bar",
                Icon::Tabs,
                "View in tab bar",
                false,
                cx.listener(|card, _, window, cx| {
                    card.dismissed = true;
                    card.view.reveal_snapshot_tab(&card.lane, card.at, cx);
                    window.refresh();
                    cx.notify();
                    cx.stop_propagation();
                }),
            ));
        }
        div()
            .id("history-timeline-hover-card")
            .occlude()
            .child(hover_card::tab_card_body(
                &self.look,
                &self.icon,
                hover_card::card_title(self.tab.title.clone().into(), &self.look),
                &self.tab.url,
                self.full_url,
                Some(
                    div()
                        .mt(px(space::XS))
                        .text_size(px(type_size::caption()))
                        .line_height(px(line_height::caption()))
                        .text_color(self.look.p.text_secondary)
                        .child(self.timing.clone())
                        .into_any_element(),
                ),
                actions,
            ))
            .into_any_element()
    }
}

pub(super) fn reveal_face(
    face: gpui::Stateful<gpui::Div>,
    view: &TimelineView,
    lane: &str,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    if view.ui.read(cx).reveal_snapshot_lane.as_deref() != Some(lane) {
        return face;
    }
    let ui = view.ui.clone();
    let lane = lane.to_owned();
    face.child(
        canvas(
            move |bounds, window, cx| {
                let scroll = ui.read(cx).snapshot_scroll.clone();
                let frame = scroll.bounds();
                let nearest = |leading: Pixels, trailing: Pixels| {
                    if leading > Pixels::ZERO {
                        leading
                    } else {
                        trailing.min(Pixels::ZERO)
                    }
                };
                let delta = point(
                    nearest(frame.left() - bounds.left(), frame.right() - bounds.right()),
                    nearest(frame.top() - bounds.top(), frame.bottom() - bounds.bottom()),
                );
                window.on_next_frame(move |_, cx| {
                    ui.update(cx, |ui, cx| {
                        if ui.reveal_snapshot_lane.as_ref() == Some(&lane) {
                            ui.reveal_snapshot_lane = None;
                            scroll.set_offset(scroll.offset() + delta);
                            cx.notify();
                        }
                    });
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0(),
    )
}
