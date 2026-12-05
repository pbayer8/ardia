use std::sync::Arc;
use std::time::{Duration, Instant};

use ardia_state::{BrowserState, TabId, WindowId};
use gpui::Window;

use crate::host::{TimeMachineTransition, UiHost, time_machine_mode};

const DURATION: Duration = Duration::from_millis(340);

#[derive(Default)]
pub(super) struct Transition {
    running: Option<Running>,
    frame_requested: bool,
}

struct Running {
    layer: Box<dyn TimeMachineTransition>,
    start: Option<Instant>,
    entering: bool,
    arriving: Vec<(TabId, Option<u64>)>,
    deadline: Instant,
}

impl Transition {
    pub(super) fn begin(
        &mut self,
        old: &BrowserState,
        new: &BrowserState,
        id: &WindowId,
        host: &Arc<dyn UiHost>,
        window: &Window,
        animate: bool,
    ) {
        match time_machine_mode(old, id).zip(time_machine_mode(new, id)) {
            Some((was, entering)) if was != entering => {
                self.running = if animate {
                    host.time_machine_transition(window, entering).map(|layer| {
                        let arriving = if entering {
                            Vec::new()
                        } else {
                            super::browser_window::shown_page_ids_in(new, id)
                                .into_iter()
                                .filter_map(|id| {
                                    let tab = new.tab(id.as_str())?;
                                    if let Some(frame) = host.page_frame(&id) {
                                        frame.widget_hidden.then_some((id, Some(frame.mark)))
                                    } else if ardia_state::engines::tab_engine(new, id.as_str())
                                        == ardia_state::model::PageEngine::Chromium
                                        && crate::pages::InternalPage::of(&tab.url).is_none()
                                        && !crate::plugins::overlays::shows_plugin_page(
                                            host, &tab.url,
                                        )
                                        && !crate::content::toolbar::is_new_tab_page(Some(tab))
                                    {
                                        Some((id, None))
                                    } else {
                                        None
                                    }
                                })
                                .collect()
                        };
                        Running {
                            layer,
                            start: None,
                            entering,
                            arriving,
                            deadline: crate::sidebar::motion_clock::now()
                                + super::switch_hold::SWITCH_HOLD_MAX,
                        }
                    })
                } else {
                    None
                };
            }
            None => self.running = None,
            _ => {}
        }
    }

    pub(super) fn request_frame(&mut self) -> bool {
        if self.frame_requested || self.running.is_none() {
            return false;
        }
        self.frame_requested = true;
        true
    }

    pub(super) fn running(&self) -> bool {
        self.running.is_some()
    }

    pub(super) fn advance(
        &mut self,
        now: Instant,
        reduce_motion: bool,
        host: &dyn UiHost,
        window: &mut Window,
    ) {
        self.frame_requested = false;
        if reduce_motion {
            self.running = None;
        }
        let Some(running) = &mut self.running else {
            return;
        };
        if running.start.is_none()
            && now < running.deadline
            && running.arriving.iter().any(|(tab, mark)| {
                host.page_frame(tab)
                    .is_none_or(|frame| frame.widget_hidden || Some(frame.mark) == *mark)
            })
        {
            window.refresh();
            return;
        }
        let start = *running.start.get_or_insert(now);
        let progress = now.saturating_duration_since(start).as_secs_f32() / DURATION.as_secs_f32();
        if progress >= 1. || !running.layer.draw(progress, running.entering) {
            self.running = None;
        }
    }
}
