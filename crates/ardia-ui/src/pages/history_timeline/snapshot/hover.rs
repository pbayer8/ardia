use super::{
    FolderKey, INFERRED_LAYOUT_LABEL, Row, SnapshotAppearance, TimelineView,
    restore::{Destination, Selection},
};
use crate::look::Look;
use crate::primitives::controls::tooltip;
use crate::primitives::favicon::Favicon;
use crate::primitives::icons::{Icon, icon};
use crate::primitives::tokens::{Curve, duration, hover_fade, line_height, space, type_size};
use crate::scale::px;
use crate::sidebar::{hover_card, motion_clock};
use ardia_theme::motion::{HOVER_CARD_DELAY_MS, Spring};
use gpui::{
    AnchoredPositionMode, App, Context, FocusHandle, IntoElement, MouseButton, ParentElement,
    Pixels, Point, Render, RenderOnce, SharedString, Window, anchored, deferred, div, prelude::*,
};
use std::time::{Duration, Instant};

#[derive(Clone, PartialEq)]
enum Target {
    Tab(String),
    Folder(FolderKey, SharedString),
}

pub(in crate::pages::history_timeline) struct PutBackPulse {
    target: Target,
    pub(super) moment: u64,
    started: Instant,
    from: f32,
    _expiry: gpui::Task<()>,
}

impl PutBackPulse {
    fn start(card: &Card, cx: &mut App) {
        card.view.ui.update(cx, |ui, cx| {
            let started = motion_clock::now();
            let from = ui
                .put_back_pulse
                .as_ref()
                .filter(|pulse| pulse.target == card.target && pulse.moment == ui.moment)
                .map_or(1., |pulse| pulse.scale(started));
            let expiry = cx.spawn(async move |ui, cx| {
                cx.background_executor().timer(duration::SLOW).await;
                let _ = ui.update(cx, |ui, cx| {
                    ui.put_back_pulse = None;
                    cx.notify();
                });
            });
            ui.put_back_pulse = Some(Self {
                target: card.target.clone(),
                moment: ui.moment,
                started,
                from,
                _expiry: expiry,
            });
            cx.notify();
        });
    }

    fn scale(&self, now: Instant) -> f32 {
        put_back_scale(self.from, now.saturating_duration_since(self.started))
    }
}

fn put_back_scale(from: f32, elapsed: Duration) -> f32 {
    let peak = 1.05;
    if elapsed < hover_fade::SHOW {
        let t = elapsed.as_secs_f32() / hover_fade::SHOW.as_secs_f32();
        from + (peak - from) * Curve::Enter.ease(t)
    } else if elapsed < duration::SLOW {
        let t = (elapsed - hover_fade::SHOW).as_secs_f64();
        peak + (1. - peak) * Spring::HOVER_CARD_DISMISS.value(t, 0.) as f32
    } else {
        1.
    }
}

pub(super) fn attach(
    face: gpui::Stateful<gpui::Div>,
    view: &TimelineView,
    style: &SnapshotAppearance,
    row: &Row<'_>,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    attach_card(
        super::timeline_card::reveal_face(face, view, &row.lane.id, cx)
            .debug_selector(|| format!("history-snapshot-tab-face:{}", row.lane.id))
            .when(row.meta.inferred, |s| s.opacity(0.75)),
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
    let ui = view.ui.read(cx);
    let face = if let Target::Tab(lane) = &target
        && let Some(width) =
            ui.graph
                .read(cx)
                .snapshot_outline(lane, ui.playhead, cx.reduce_motion())
    {
        face.child(
            div()
                .debug_selector(|| "history-snapshot-reveal-outline".into())
                .absolute()
                .inset_0()
                .rounded(px(crate::sidebar::row_look::chrome_radius()))
                .border(px(width))
                .border_color(style.look.p.form_accent),
        )
    } else {
        face
    };
    let face = face.when_some(
        ui.put_back_pulse
            .as_ref()
            .filter(|pulse| pulse.target == target && pulse.moment == ui.moment),
        |face, pulse| {
            if cx.reduce_motion() {
                face.child(
                    div()
                        .debug_selector(|| "history-put-back-check".into())
                        .absolute()
                        .top(px(1.))
                        .right(px(2.))
                        .child(icon(Icon::CheckCircleFill, 12., style.look.p.text)),
                )
            } else {
                face.scale(pulse.scale(motion_clock::now()))
            }
        },
    );
    let Some(selection) = Selection::new(view, recorded_window, cx) else {
        return face.tooltip(tooltip(label, &style.look.p));
    };
    let ui = view.ui.clone();
    let clicked = target.clone();
    let face = face.on_mouse_down(MouseButton::Right, move |event, window, cx| {
        let focus = cx.focus_handle();
        let previous = window.focused(cx);
        window.focus(&focus, cx);
        window.prevent_default();
        ui.update(cx, |ui, cx| {
            ui.context_card = Some(ContextCard {
                target: clicked.clone(),
                position: event.position,
                focus,
                previous,
            });
            cx.notify();
        });
        cx.stop_propagation();
    });
    let open = view.ui.read(cx).context_card.as_ref();
    if open.is_some_and(|open| open.target != target) {
        return face;
    }
    if open.is_none() && !state.settings.show_tab_hover_menu {
        return face.tooltip(tooltip(label, &style.look.p));
    }
    let card = Card {
        view: view.clone(),
        look: style.look.surface().clone(),
        target,
        selection,
        full_url: state.settings.show_full_url_in_tab_hover_menu,
        dismissed: false,
    };
    if let Some(open) = open {
        return face.child(ContextMenu {
            open: open.clone(),
            card,
        });
    }
    face.hoverable_tooltip(move |_, cx| cx.new(|_| card.clone()).into())
        .tooltip_show_delay(Duration::from_millis(HOVER_CARD_DELAY_MS))
}

#[derive(Clone)]
pub(in crate::pages::history_timeline) struct ContextCard {
    target: Target,
    position: Point<Pixels>,
    focus: FocusHandle,
    previous: Option<FocusHandle>,
}

impl ContextCard {
    fn close(view: &TimelineView, window: &mut Window, cx: &mut App) {
        let open = view.ui.update(cx, |ui, cx| {
            let open = ui.context_card.take();
            if open.is_some() {
                cx.notify();
            }
            open
        });
        if let Some(open) = open
            && open.focus.contains_focused(window, cx)
            && let Some(previous) = open.previous
        {
            window.focus(&previous, cx);
        }
    }
}

#[derive(IntoElement)]
struct ContextMenu {
    open: ContextCard,
    card: Card,
}

impl RenderOnce for ContextMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let outside = self.card.view.clone();
        let escape = outside.clone();
        let body = window.use_state(cx, |_, _| self.card);
        deferred(
            anchored()
                .position_mode(AnchoredPositionMode::Window)
                .position(self.open.position)
                .snap_to_window_with_margin(crate::scale::px(8.))
                .child(
                    div()
                        .id("history-snapshot-context-card")
                        .occlude()
                        .track_focus(&self.open.focus)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down_out(move |_, window, cx| {
                            ContextCard::close(&outside, window, cx)
                        })
                        .on_action(move |_: &crate::keybindings::Dismiss, window, cx| {
                            ContextCard::close(&escape, window, cx);
                        })
                        .child(body),
                ),
        )
        .with_priority(2)
    }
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
        if self.dismissed || ui.pending_restore.is_some() || !self.selection.follow(ui) {
            return div();
        }
        let (favicon, title, url, key, label, can_restore, inferred) = match &self.target {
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
                    row.meta.inferred,
                )
            }
            Target::Folder(key, title) => (
                Favicon::Glyph(Icon::Folder),
                title.clone(),
                "",
                "put-back-group",
                "Put back group",
                self.selection.restorable_rows(Some(key)).next().is_some(),
                false,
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
                ContextCard::close(&card.view, window, cx);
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
                if Destination::of(&card.view).put_back(
                    &card.view.ui,
                    card.view.host.as_ref(),
                    card.selection.at,
                    tabs,
                    cx,
                ) {
                    PutBackPulse::start(card, cx);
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
            cx.listener(|card, _, window, cx| {
                card.dismissed = true;
                ContextCard::close(&card.view, window, cx);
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
            inferred.then(|| {
                div()
                    .mt(px(space::XS))
                    .text_size(px(type_size::caption()))
                    .line_height(px(line_height::caption()))
                    .text_color(self.look.p.text_secondary)
                    .child(INFERRED_LAYOUT_LABEL)
                    .into_any_element()
            }),
            if can_restore {
                vec![put_back, inspect]
            } else {
                vec![inspect]
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_back_lifts_rebounds_once_and_settles_at_rest() {
        let scale = |ms| put_back_scale(1., Duration::from_millis(ms));
        assert_eq!(scale(0), 1.);
        assert!(scale(16) > 1.);
        assert!((scale(50) - 1.05).abs() < 0.001);
        assert!(scale(100) < scale(50) && scale(100) > 1.);
        assert!(scale(175) < 1. && scale(175) > 0.995);
        assert_eq!(scale(250), 1.);
        assert_eq!(scale(400), 1.);
        assert_eq!(put_back_scale(scale(100), Duration::ZERO), scale(100));
    }
}
