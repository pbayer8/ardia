use ardia_engine::EngineTabId;

use crate::coordinator::AppCoordinator;

pub const HANDLER: &str = "scrollDirection";

pub fn payload(on: bool) -> &'static str {
    if on { "true" } else { "false" }
}

pub fn tells_every_page(told: Option<bool>, wanted: bool) -> bool {
    told != Some(wanted)
}

pub const ASK: &str = "scrollDirectionAsk";

impl AppCoordinator {
    fn hides_toolbar_while_scrolling(&self) -> bool {
        self.store()
            .snapshot()
            .settings
            .hide_toolbar_while_scrolling
    }

    fn switch_page_scroll_direction(&self, tab: EngineTabId, on: bool) {
        if let Some(engine) = self.engine()
            && let Err(problem) = engine.call_page(tab, HANDLER, payload(on))
        {
            log::debug!("{tab} didn't take the scroll direction switch: {problem}");
        }
    }

    pub(crate) fn tell_page_scroll_direction(&self, tab: EngineTabId) {
        if self.hides_toolbar_while_scrolling() {
            self.switch_page_scroll_direction(tab, true);
        }
    }

    pub(crate) fn answer_page_scroll_direction(&self, tab: EngineTabId) {
        self.switch_page_scroll_direction(tab, self.hides_toolbar_while_scrolling());
    }

    pub(crate) fn sync_page_scroll_direction(&self, wanted: bool) {
        let (tabs, shown) = {
            let mut bridge = self.bridge.lock();
            let told = bridge.page_scroll_direction.replace(wanted);
            if !tells_every_page(told, wanted) {
                return;
            }
            let shown = !wanted && !bridge.scrolled_down.is_empty();
            if !wanted {
                bridge.scrolled_down.clear();
            }
            let tabs: Vec<EngineTabId> = bridge.tabs.iter().map(|(_, tab)| *tab).collect();
            (tabs, shown)
        };
        if shown {
            self.signal.emit(ardia_ui::host_data::HostTopics::PAGE);
        }
        for tab in tabs {
            self.switch_page_scroll_direction(tab, wanted);
        }
    }
}

#[cfg(test)]
mod tests {
    use ardia_engine::{EngineEvent, PageMessage};
    use ardia_state::actions::Action;
    use ardia_state::settings::SettingsPatch;

    use super::*;
    use crate::tab_lifecycle::tests::World;

    fn switches(world: &World, tab: EngineTabId) -> Vec<String> {
        world
            .engine
            .page_calls(tab)
            .into_iter()
            .filter(|(kind, _, _)| kind == HANDLER)
            .map(|(_, _, json)| json)
            .collect()
    }

    fn hello(world: &World, tab: EngineTabId, main_frame: bool) {
        page_says(world, tab, "hello", "{\"top\":true}", main_frame);
    }

    fn page_says(world: &World, tab: EngineTabId, kind: &str, json: &str, main_frame: bool) {
        world.engine.emit(EngineEvent::PageMessage {
            tab,
            message: PageMessage {
                kind: kind.into(),
                json: json.into(),
                frame_id: if main_frame {
                    String::new()
                } else {
                    "child".into()
                },
                main_frame,
                origin: None,
            },
        });
        world.pump();
    }

    fn hide_toolbar(world: &World, on: bool) {
        world.app.dispatch_quietly(Action::UpdateSettings {
            patch: SettingsPatch::new().set("hideToolbarWhileScrolling", on),
            from_sync: false,
        });
        world.pump();
    }

    #[test]
    fn pages_track_scroll_direction_only_while_the_toolbar_hides_on_scroll() {
        let _scope = crate::control_scope::ControlScope::isolated();
        let world = World::new(2);
        let front = world.engine_tab(&world.front);
        let hidden = world.engine_tab(&world.hidden[0]);
        hello(&world, front, true);
        assert!(switches(&world, front).is_empty());

        hide_toolbar(&world, true);
        assert_eq!(switches(&world, front), ["true"]);
        assert_eq!(switches(&world, hidden), ["true"]);

        hello(&world, front, true);
        hello(&world, front, false);
        assert_eq!(switches(&world, front), ["true", "true"]);

        hide_toolbar(&world, false);
        assert_eq!(switches(&world, front), ["true", "true", "false"]);
        assert_eq!(switches(&world, hidden), ["true", "false"]);

        hello(&world, hidden, true);
        world.app.sync_page_scroll_direction(false);
        assert_eq!(switches(&world, hidden), ["true", "false"]);
    }

    #[test]
    fn a_page_back_from_the_cache_or_a_prerender_gets_the_setting_as_it_is_now() {
        let _scope = crate::control_scope::ControlScope::isolated();
        let world = World::new(1);
        let front = world.engine_tab(&world.front);
        page_says(&world, front, ASK, "{}", true);
        assert_eq!(switches(&world, front), ["false"]);

        hide_toolbar(&world, true);
        assert_eq!(switches(&world, front), ["false", "true"]);
        page_says(&world, front, ASK, "{}", true);
        assert_eq!(switches(&world, front), ["false", "true", "true"]);

        page_says(&world, front, ASK, "{}", false);
        assert_eq!(switches(&world, front), ["false", "true", "true"]);
    }

    #[test]
    fn turning_the_setting_back_on_at_the_top_of_a_page_keeps_the_toolbar() {
        let _scope = crate::control_scope::ControlScope::isolated();
        let world = World::new(1);
        let front = world.engine_tab(&world.front);
        let tab = world.front.clone();
        hide_toolbar(&world, true);
        page_says(&world, front, "scroll", "{\"state\":\"down\"}", true);
        assert!(world.app.bridge.lock().scrolled_down.contains(&tab));

        hide_toolbar(&world, false);
        assert!(!world.app.bridge.lock().scrolled_down.contains(&tab));
        page_says(&world, front, "scroll", "{\"state\":\"top\"}", true);
        hide_toolbar(&world, true);
        assert!(!world.app.bridge.lock().scrolled_down.contains(&tab));

        page_says(&world, front, "scroll", "{\"state\":\"down\"}", true);
        assert!(world.app.bridge.lock().scrolled_down.contains(&tab));
    }

    #[test]
    fn turning_the_setting_off_after_a_launch_with_it_on_reaches_every_page() {
        let _scope = crate::control_scope::ControlScope::isolated();
        let world = World::new(1);
        let front = world.engine_tab(&world.front);
        let hidden = world.engine_tab(&world.hidden[0]);
        hide_toolbar(&world, true);
        world.app.bridge.lock().page_scroll_direction = None;
        let told_front = switches(&world, front).len();
        let told_hidden = switches(&world, hidden).len();
        hello(&world, front, true);
        hello(&world, hidden, true);
        assert_eq!(switches(&world, front)[told_front..], ["true"]);
        assert_eq!(switches(&world, hidden)[told_hidden..], ["true"]);

        hide_toolbar(&world, false);
        assert_eq!(switches(&world, front)[told_front..], ["true", "false"]);
        assert_eq!(switches(&world, hidden)[told_hidden..], ["true", "false"]);
    }

    #[test]
    fn turning_the_setting_off_and_on_before_the_pump_still_shows_the_toolbar() {
        let _scope = crate::control_scope::ControlScope::isolated();
        let world = World::new(1);
        let front = world.engine_tab(&world.front);
        let tab = world.front.clone();
        hide_toolbar(&world, true);
        page_says(&world, front, "scroll", "{\"state\":\"down\"}", true);
        assert!(world.app.bridge.lock().scrolled_down.contains(&tab));
        let told = switches(&world, front).len();

        for on in [false, true] {
            world.app.dispatch_quietly(Action::UpdateSettings {
                patch: SettingsPatch::new().set("hideToolbarWhileScrolling", on),
                from_sync: false,
            });
        }
        world.pump();
        assert!(!world.app.bridge.lock().scrolled_down.contains(&tab));
        assert_eq!(switches(&world, front)[told..], ["false", "true"]);
    }

    #[test]
    fn only_a_change_from_what_the_pages_were_told_reaches_every_page() {
        assert!(tells_every_page(None, false));
        assert!(tells_every_page(None, true));
        assert!(!tells_every_page(Some(true), true));
        assert!(tells_every_page(Some(true), false));
        assert!(!tells_every_page(Some(false), false));
        assert_eq!(payload(true), "true");
        assert_eq!(payload(false), "false");
    }
}
