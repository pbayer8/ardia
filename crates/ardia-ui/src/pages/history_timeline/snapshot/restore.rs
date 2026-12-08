use super::{FolderKey, Row, TimelineView};
use crate::host::UiHost;
use crate::look::Look;
use crate::pages::history_timeline::{TimelineSession, TimelineUi, date_label};
use crate::pages::history_timeline_model::TimelineSlice;
use crate::primitives::a11y::{Accessible, Role};
use crate::primitives::controls::{
    ButtonKind, CloseButton, CloseLook, PushButton, focus_ring, keyboard_focus, keyboard_only,
};
use crate::primitives::icons::{Icon, icon};
use crate::primitives::sheets::{Dialog, dialog_title};
use crate::primitives::tokens::{SheetSize, space, type_size};
use crate::scale::px;
use crate::sidebar::folders::plural_tabs;
use ardia_state::actions::HistoryRestoreTab;
use ardia_state::history::TabPlacement;
use ardia_state::omnibox::url::is_time_machine_url;
use ardia_state::{Action, ProfileId, TabId, WindowId};
use gpui::{
    AnyElement, App, Entity, IntoElement, ParentElement, Window, deferred, div, prelude::*,
};
use std::rc::Rc;
use std::sync::Arc;

#[derive(Clone)]
pub(super) struct Selection {
    day: Rc<TimelineSlice>,
    pub(super) at: i64,
    moment: u64,
    window: String,
}

impl Selection {
    pub(super) fn new(view: &TimelineView, recorded_window: &str, cx: &App) -> Option<Self> {
        let ui = view.ui.read(cx);
        Some(Self {
            day: ui.slice.clone()?,
            at: ui.playhead,
            moment: ui.moment,
            window: recorded_window.to_owned(),
        })
    }

    pub(super) fn follow(&mut self, ui: &TimelineUi) -> bool {
        if self.moment != ui.moment {
            return false;
        }
        if self.at != ui.playhead
            && let Some(day) = ui.slice.clone()
        {
            self.at = ui.playhead;
            self.day = day;
        }
        true
    }

    pub(super) fn restorable_rows<'a>(
        &'a self,
        folder: Option<&'a FolderKey>,
    ) -> impl Iterator<Item = Row<'a>> {
        self.day
            .lanes
            .iter()
            .filter_map(|lane| Row::at(lane, self.at))
            .filter(move |row| {
                row.meta.window == self.window
                    && row.can_restore()
                    && match folder {
                        None => true,
                        Some(FolderKey::Group(id)) => {
                            row.meta.groups.iter().any(|group| &group.id == id)
                        }
                        Some(FolderKey::Tile(id)) => row
                            .meta
                            .tile_folder
                            .as_ref()
                            .is_some_and(|group| &group.id == id),
                    }
            })
    }

    pub(super) fn tab(&self, lane: &str) -> Option<Row<'_>> {
        self.day
            .lanes
            .iter()
            .find(|candidate| candidate.id == lane)
            .and_then(|lane| Row::at(lane, self.at))
            .filter(|row| row.meta.window == self.window)
    }

    pub(super) fn inspect_folder(&self, key: &FolderKey, view: &TimelineView, cx: &mut App) {
        view.ui.update(cx, |ui, cx| {
            ui.selected = None;
            ui.return_to_search = false;
            ui.snapshot_window = Some(self.window.clone());
            ui.graph.update(cx, |graph, cx| {
                graph.focus_snapshot_folder(key, &self.day, self.at);
                cx.notify();
            });
            cx.notify();
        });
    }

    pub(super) fn tabs(&self, folder: Option<&FolderKey>) -> Vec<HistoryRestoreTab> {
        let mut rows: Vec<_> = self.restorable_rows(folder).collect();
        rows.sort_by_key(|row| (row.meta.order.unwrap_or(usize::MAX), row.lane.start));
        rows.iter().map(Row::restore_tab).collect()
    }
}

impl Row<'_> {
    pub(super) fn can_restore(&self) -> bool {
        HistoryRestoreTab::can_restore_url(&self.visit.url)
    }

    pub(super) fn restore_tab(&self) -> HistoryRestoreTab {
        let meta = self.meta;
        let source = self.lane.id.strip_prefix("tab:").and_then(|lane| {
            let (id, generation) = lane.rsplit_once(':')?;
            Some((TabId::from(id), generation.parse().ok()?))
        });
        HistoryRestoreTab {
            source,
            url: self.visit.url.clone(),
            title: self.visit.title.clone(),
            favicon: self.visit.favicon.clone(),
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
        }
    }
}

#[derive(Clone)]
pub(super) struct Destination {
    history: TabId,
    profile: ProfileId,
    window: WindowId,
}

impl Destination {
    pub(super) fn of(view: &TimelineView) -> Self {
        Self {
            history: view.tab.clone(),
            profile: view.profile.clone(),
            window: view.window.clone(),
        }
    }

    fn exit(&self, host: &dyn UiHost, preferred: Option<&TabId>) {
        let state = host.store().snapshot();
        let Some(history) = state.active_tab(self.window.as_str()).filter(|tab| {
            tab.id == self.history
                && tab.profile_id == self.profile
                && state.shows_time_machine(tab)
        }) else {
            return;
        };
        let next = state
            .view_tabs(self.window.as_str(), Some(&self.profile))
            .into_iter()
            .filter(|tab| !tab.live.peek && !is_time_machine_url(&tab.url))
            .max_by_key(|tab| (Some(&tab.id) == preferred, tab.last_active_at));
        let action = match next {
            Some(tab) => Action::ActivateTab {
                tab: tab.id.clone(),
            },
            None if !is_time_machine_url(history.pin_home()) => Action::ReturnToPinnedUrl {
                tab: self.history.clone(),
            },
            None => Action::NewTab {
                window: self.window.clone(),
                tab: ardia_state::NewTab::default(),
            },
        };
        host.dispatch(action);
    }

    fn restore(
        &self,
        host: &dyn UiHost,
        tabs: Vec<HistoryRestoreTab>,
        close_others: bool,
    ) -> Option<TabId> {
        host.dispatch_for_tab(Action::RestoreHistorySnapshot {
            window: self.window.clone(),
            profile: self.profile.clone(),
            history_tab: self.history.clone(),
            tabs,
            close_others,
        })
    }

    pub(super) fn put_back(
        &self,
        ui: &Entity<TimelineUi>,
        host: &dyn UiHost,
        at: i64,
        tabs: Vec<HistoryRestoreTab>,
        cx: &mut App,
    ) -> bool {
        if self.restore(host, tabs, false).is_none() {
            return false;
        }
        let state = host.store().snapshot();
        ui.update(cx, |ui, cx| {
            if ui.needs_reload(&state, &self.profile) {
                ui.reload(&state, &self.profile, &self.window, cx);
            }
            if ui.playhead != at {
                ui.seek(at, cx);
            }
        });
        true
    }
}

#[derive(Clone)]
pub(in crate::pages::history_timeline) struct PendingRestore {
    selection: Selection,
    count: usize,
    complete: bool,
    destination: Destination,
    failed: bool,
}

impl TimelineView {
    pub(super) fn exit_time_machine(&self, window: &mut Window, cx: &mut App) {
        Destination::of(self).exit(self.host.as_ref(), None);
        window.refresh();
        cx.stop_propagation();
    }

    pub(super) fn restore_snapshot_button(
        &self,
        rows: &[Row<'_>],
        look: &Look,
        top: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let count = rows.iter().filter(|row| row.can_restore()).count();
        let pending = rows.first().filter(|_| count > 0).and_then(|row| {
            Some(PendingRestore {
                selection: Selection::new(self, &row.meta.window, cx)?,
                count,
                complete: count == rows.len(),
                destination: Destination::of(self),
                failed: false,
            })
        });
        let ui = self.ui.clone();
        let enabled = pending.is_some();
        let id = "history-restore-snapshot".into();
        let focus = keyboard_focus(&id, enabled, window, cx);
        let radius = crate::sidebar::row_look::chrome_radius();
        let height = if top {
            26.
        } else {
            crate::window::layout::ARC_FIELD_ROW
        };
        keyboard_only(div().id(id), &focus)
            .debug_selector(|| "history-restore-snapshot".into())
            .a11y_button("Restore Snapshot")
            .aria_disabled(!enabled)
            .map(|button| super::chrome::field_surface(button, look, radius, enabled))
            .h(px(height))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(space::XS))
            .when(!enabled, |s| s.opacity(0.5))
            .child(icon(Icon::Undo, 13., look.p.text_secondary))
            .child("Restore Snapshot")
            .when(focus.is_focused(window), |s| {
                s.child(focus_ring(look.p.form_accent, radius, false))
            })
            .when_some(pending, |s, pending| {
                s.on_click(move |_, window, cx| {
                    ui.update(cx, |ui, cx| {
                        ui.pending_restore = Some(pending.clone());
                        ui.date_menu = None;
                        cx.notify();
                    });
                    window.refresh();
                    cx.stop_propagation();
                })
            })
            .into_any_element()
    }
}

impl TimelineSession {
    pub(crate) fn restore_dialog(
        &self,
        host: &Arc<dyn UiHost>,
        window_id: &WindowId,
        look: &Look,
        cx: &App,
    ) -> Option<AnyElement> {
        let p = &look.p;
        let pending = self
            .ui
            .read(cx)
            .pending_restore
            .as_ref()
            .filter(|s| &s.destination.window == window_id)?;
        let mut description = format!(
            "{} from {}.",
            plural_tabs(pending.count),
            date_label(pending.selection.at, "%b %-d, %Y at %H:%M")
        );
        if !pending.complete {
            description
                .push_str(" Some tabs have no restorable address. Other open tabs will be kept.");
        }
        let choose = |close_others: Option<bool>| {
            let ui = self.ui.clone();
            let host = host.clone();
            move |window: &mut Window, cx: &mut App| {
                let pending = ui.update(cx, |ui, cx| {
                    cx.notify();
                    ui.pending_restore.take()
                });
                if let (Some(pending), Some(close_others)) = (pending, close_others) {
                    if let Some(tab) = pending.destination.restore(
                        host.as_ref(),
                        pending.selection.tabs(None),
                        close_others,
                    ) {
                        pending.destination.exit(host.as_ref(), Some(&tab));
                        ardia_telemetry::counts::count(if close_others {
                            "history_time_machine_snapshots_replaced"
                        } else {
                            "history_time_machine_snapshots_restored"
                        });
                    } else {
                        ui.update(cx, |ui, cx| {
                            ui.pending_restore = Some(PendingRestore {
                                failed: true,
                                ..pending
                            });
                            cx.notify();
                        });
                    }
                }
                window.refresh();
                cx.stop_propagation();
            }
        };
        let dismiss = choose(None);
        let close = choose(None);
        let button = |id: &'static str, label: &'static str, close_others, kind, glyph| {
            let disabled = close_others && !pending.complete;
            let choose = choose(Some(close_others));
            div()
                .debug_selector(move || id.into())
                .flex()
                .flex_col()
                .child(
                    PushButton::new(id, label, p)
                        .disabled(disabled)
                        .kind(kind)
                        .height(36.)
                        .icon(glyph)
                        .when(look.glass, |button| button.glass(look))
                        .on_click(move |_, window, cx| choose(window, cx)),
                )
        };
        let content = div()
            .id("restore-snapshot-options")
            .a11y(Role::Dialog, "Restore Snapshot")
            .debug_selector(|| "history-restore-dialog".into())
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(space::M))
                    .child(
                        dialog_title(
                            "Restore Snapshot",
                            Some(description.into()),
                            Some(icon(Icon::History, 23., p.icon).into_any_element()),
                            p,
                        )
                        .flex_1()
                        .min_w_0(),
                    )
                    .child(
                        div()
                            .debug_selector(|| "history-restore-close".into())
                            .child(
                                CloseButton::new("history-restore-close", CloseLook::Panel, p)
                                    .tooltip("Close restore dialog")
                                    .tab_stop()
                                    .on_click(move |_, window, cx| close(window, cx)),
                            ),
                    ),
            )
            .when(pending.failed, |dialog| {
                dialog.child(
                    div()
                        .mt(px(space::S))
                        .text_size(px(type_size::small()))
                        .text_color(p.destructive)
                        .child("This snapshot could not be restored."),
                )
            })
            .child(
                div()
                    .mt(px(space::XL))
                    .flex()
                    .flex_col()
                    .gap(px(space::S))
                    .child(button(
                        "history-restore-tabs",
                        "Restore tabs",
                        false,
                        if look.glass {
                            ButtonKind::Plain
                        } else {
                            ButtonKind::Primary
                        },
                        Icon::Plus,
                    ))
                    .child(button(
                        "history-restore-and-close",
                        "Restore and close other tabs in this space",
                        true,
                        ButtonKind::Destructive,
                        Icon::Tabs,
                    )),
            );
        Some(
            deferred(
                div()
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_action(move |_: &crate::keybindings::Dismiss, window, cx| {
                        dismiss(window, cx)
                    })
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .child(
                        Dialog::new("history-restore-dialog", SheetSize::S, p)
                            .on_dismiss(choose(None))
                            .on_submit(choose(Some(false)))
                            .child(content),
                    ),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }
}
