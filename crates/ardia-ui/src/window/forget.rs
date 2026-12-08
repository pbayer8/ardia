use std::collections::HashMap;

use ardia_state::WindowId;
use gpui::App;

pub(crate) fn owns(key: &str, window: &str) -> bool {
    key.strip_prefix(window)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
}

pub(crate) fn owns_after(key: &str, prefix: &str, window: &str) -> bool {
    key.strip_prefix(prefix)
        .is_some_and(|rest| owns(rest, window))
}

pub(crate) fn drop_window_keys<V, S>(map: &mut HashMap<String, V, S>, window: &str) {
    map.retain(|key, _| !owns(key, window));
}

pub(crate) fn drop_window_pairs<K, V, S>(map: &mut HashMap<(String, K), V, S>, window: &str) {
    map.retain(|(owner, _), _| owner != window);
}

#[cfg(test)]
pub(crate) fn count_window_keys<V, S>(map: &HashMap<String, V, S>, window: &str) -> usize {
    map.keys().filter(|key| owns(key, window)).count()
}

#[cfg(test)]
pub(crate) fn count_window_pairs<K, V, S>(map: &HashMap<(String, K), V, S>, window: &str) -> usize {
    map.keys().filter(|(owner, _)| owner == window).count()
}

pub fn forget_window(window: &WindowId, cx: &mut App) {
    let key = window.as_str();
    if let Some(handle) = crate::window::WindowRegistry::get(window, cx) {
        let gpui_window = gpui::AnyWindowHandle::from(handle).window_id();
        crate::sidebar::group_list::motion::forget_window(gpui_window, cx);
        crate::primitives::hover_fill::forget_window(gpui_window);
        crate::content::pane_drag::forget_window(gpui_window, cx);
        crate::popovers::context_menu::forget_focus_back(gpui_window);
    }
    crate::sidebar::tab_strip::forget_window(window);
    crate::sidebar::selected_pill::forget_window(key);
    crate::sidebar::scroll_edge::forget_window(key);
    crate::sidebar::tile_letters::forget_window(key);
    crate::sidebar::drag::forget_window(key);
    crate::sidebar::tab_row::forget_window(key);
    crate::sidebar::strip_hover::forget_window(key);
    crate::sidebar::list_motion::forget_window(key);
    crate::sidebar::active_indicator::forget_window(key);
    crate::sidebar::tab_badge_motion::forget_window(key);
    crate::sidebar::group_list::forget_window(key);
    crate::sidebar::forget_window(key);
    crate::sidebar::tab_switcher::forget_window(key);
    crate::sidebar::search_tabs::close(key);
    crate::sidebar::hover_card::forget_window(key);
    crate::sidebar::icon_picker::close(key);
    crate::sidebar::completed_footer::forget_window(key);
    crate::sidebar::footer::forget_window(key);
    crate::sidebar::pager::forget_window(key);
    crate::sidebar::resize::forget_window(key);
    crate::sidebar::drag_motion::forget_window(key);
    crate::sidebar::row_look::forget_window(key);
    crate::sidebar::dock_drag::forget_window(key);
    crate::sidebar::strip_drag::forget_window(window);
    crate::sidebar::folders::forget_window(window);
    crate::omnibox::motion::forget_window(key);
    crate::content::auto_hide::forget_window(window);
    crate::content::split_view::clear_strip_drag(key);
    crate::popovers::side_panel::forget_window(key);
    crate::popovers::closing::forget_window(key);
    crate::popovers::extensions::forget_window(window);
    crate::popovers::context_menu::forget_cached_menu(window);
    crate::primitives::haptics::forget_aim(&format!("sidebar:{key}"));
    crate::primitives::virtual_list::forget_window(key);
    crate::window::hover_hold::forget_window(key);
    crate::bookmarks_bar::menus::forget_window(key);
    crate::live::views::forget_window(key);
    crate::pages::downloads::forget_window(window);
    crate::pages::history::forget_window(window);
    crate::onboarding::tour::window_closed(window, cx);
    crate::media::marquee::forget_window(key);
    crate::media::sidebar_player::forget_window(key);
    crate::media::share::forget_window(key);
    crate::media::mini_player::forget_window(key);
    crate::bookmarks_bar::forget_window(window, cx);
    crate::chrome_slots::forget_window_views(key);
    if cx.has_global::<crate::omnibox::key_loss::BarKeyLoss>() {
        cx.global_mut::<crate::omnibox::key_loss::BarKeyLoss>()
            .forget(window);
    }
}

#[cfg(test)]
pub(crate) fn kept_for(window: &WindowId, cx: &App) -> Vec<(&'static str, usize)> {
    let key = window.as_str();
    [
        crate::sidebar::selected_pill::kept_for(key),
        crate::sidebar::scroll_edge::kept_for(key),
        crate::sidebar::tile_letters::kept_for(key),
        crate::sidebar::drag::kept_for(key),
        crate::sidebar::tab_row::kept_for(key),
        crate::sidebar::strip_hover::kept_for(key),
        crate::sidebar::list_motion::kept_for(key),
        crate::sidebar::active_indicator::kept_for(key),
        crate::sidebar::tab_badge_motion::kept_for(key),
        crate::sidebar::group_list::kept_for(key),
        crate::sidebar::kept_for(key),
        crate::sidebar::tab_switcher::kept_for(key),
        crate::sidebar::search_tabs::kept_for(key),
        crate::sidebar::hover_card::kept_for(key),
        crate::sidebar::icon_picker::kept_for(key),
        crate::sidebar::completed_footer::kept_for(key),
        crate::sidebar::footer::kept_for(key),
        crate::sidebar::pager::kept_for(key),
        crate::sidebar::resize::kept_for(key),
        crate::sidebar::drag_motion::kept_for(key),
        crate::sidebar::row_look::kept_for(key),
        crate::sidebar::dock_drag::kept_for(key),
        crate::sidebar::strip_drag::kept_for(window),
        crate::sidebar::folders::kept_for(window),
        crate::omnibox::motion::kept_for(key),
        crate::content::auto_hide::kept_for(window),
        crate::content::split_view::kept_for(key),
        crate::popovers::side_panel::kept_for(key),
        crate::popovers::closing::kept_for(key),
        crate::popovers::extensions::kept_for(window),
        crate::popovers::context_menu::kept_for(window),
        vec![(
            "haptics::AIMS",
            crate::primitives::haptics::kept_aim(&format!("sidebar:{key}")),
        )],
        crate::primitives::virtual_list::kept_for(key),
        crate::window::hover_hold::kept_for(key),
        crate::bookmarks_bar::menus::kept_for(key),
        crate::live::views::kept_for(key),
        crate::pages::downloads::kept_for(window),
        crate::pages::history::kept_for(window),
        crate::onboarding::tour::kept_for(window),
        crate::media::marquee::kept_for(key),
        crate::media::sidebar_player::kept_for(key),
        crate::media::share::kept_for(key),
        crate::media::mini_player::kept_for(key),
        crate::bookmarks_bar::kept_for(window, cx),
        crate::chrome_slots::kept_window_views(key),
    ]
    .into_iter()
    .flatten()
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_owns_its_own_keys_and_no_one_elses() {
        assert!(owns("w1", "w1"));
        assert!(owns("w1:profile", "w1"));
        assert!(!owns("w10", "w1"));
        assert!(!owns("w10:profile", "w1"));
        assert!(!owns("x:w1", "w1"));
        assert!(owns_after("edge-top:w1:p", "edge-top:", "w1"));
        assert!(!owns_after("edge-top:w12:p", "edge-top:", "w1"));
        let mut map: HashMap<String, u8> = [("w1", 1), ("w1:a", 2), ("w10", 3), ("w2:w1", 4)]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect();
        drop_window_keys(&mut map, "w1");
        assert_eq!(count_window_keys(&map, "w1"), 0);
        assert_eq!(map.len(), 2);
    }
}
