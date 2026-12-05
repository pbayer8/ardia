use std::sync::Arc;

use ardia_engine::{ContextMenuItem, ContextMenuTarget, EngineTabId};
use ardia_state::BrowserState;
use ardia_ui::UiHost;
use serde_json::Value;

use crate::coordinator::AppCoordinator;

pub const SEARCH_ITEM: &str = "search";
const CHROME_SEARCH: &str = "search";
const LABEL_LIMIT: usize = 50;
const LABEL_MIN_WORD_CUT: usize = 25;

pub fn selection_label(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = collapsed.chars().collect();
    if chars.len() <= LABEL_LIMIT {
        return collapsed;
    }
    let head: String = chars[..LABEL_LIMIT].iter().collect();
    let end = head
        .rfind(' ')
        .map(|at| head[..at].chars().count())
        .filter(|&at| at > LABEL_MIN_WORD_CUT)
        .unwrap_or(LABEL_LIMIT);
    let cut: String = chars[..end].iter().collect();
    format!("{cut}…")
}

pub fn selection_items(state: &BrowserState, target: &ContextMenuTarget) -> Vec<ContextMenuItem> {
    match target {
        ContextMenuTarget::Selection(text) if !text.trim().is_empty() => vec![ContextMenuItem {
            id: SEARCH_ITEM.to_owned(),
            title: format!(
                "Search {} for “{}”",
                state.default_search_engine().name,
                selection_label(text)
            ),
            replaces: Some(CHROME_SEARCH.to_owned()),
        }],
        _ => Vec::new(),
    }
}

fn flag(modifiers: &Value, key: &str) -> bool {
    modifiers.get(key).and_then(Value::as_bool).unwrap_or(false)
}

impl AppCoordinator {
    pub fn context_menu_items_for(
        &self,
        tab: EngineTabId,
        target: &ContextMenuTarget,
    ) -> Vec<ContextMenuItem> {
        match target {
            ContextMenuTarget::Page(_) => self.page_menu_items(tab),
            ContextMenuTarget::Selection(_) => selection_items(&self.store().snapshot(), target),
        }
    }

    fn page_menu_items(&self, tab: EngineTabId) -> Vec<ContextMenuItem> {
        self.state_tab(tab)
            .and_then(|tab| self.translate_page_menu_item(&tab))
            .map(|(id, title)| ContextMenuItem {
                id: id.to_owned(),
                title,
                replaces: None,
            })
            .into_iter()
            .collect()
    }

    pub(crate) fn context_menu_command(
        &self,
        tab: EngineTabId,
        item: &str,
        text: &str,
        modifiers: &Value,
    ) {
        if let Some(state_tab) = self.state_tab(tab)
            && let Some(me) = self.weak().upgrade()
            && me.translate_page_menu_command(state_tab, item)
        {
            return;
        }
        if item != SEARCH_ITEM {
            return;
        }
        let query = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if query.is_empty() {
            return;
        }
        let Some(tab) = self.state_tab(tab) else {
            return;
        };
        let Some(window) = self.window_of(&tab) else {
            return;
        };
        let url = self
            .store()
            .snapshot()
            .default_search_engine()
            .search_url(&query);
        let mode = ardia_ui::site::selection_open_mode(
            flag(modifiers, "metaKey"),
            flag(modifiers, "shiftKey"),
            flag(modifiers, "altKey"),
        );
        ardia_telemetry::counts::count("context_menu_selection_searches");
        if let Some(me) = self.weak().upgrade() {
            let host: Arc<dyn UiHost> = me;
            ardia_ui::pages::bookmarks::open::open_url(&host, &window, &url, mode);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_selection_is_cut_at_a_word_like_the_old_label() {
        assert_eq!(selection_label("  hello\n  world "), "hello world");
        let long = "the quick brown fox jumps over the lazy dog and keeps running far away";
        let label = selection_label(long);
        assert_eq!(label, "the quick brown fox jumps over the lazy dog and…");
        assert!(label.ends_with('…'));
        assert!(label.chars().count() <= LABEL_LIMIT + 1);
        assert!(!label.trim_end_matches('…').ends_with(' '));
        let unbroken = "a".repeat(80);
        assert_eq!(selection_label(&unbroken).chars().count(), LABEL_LIMIT + 1);
    }
}
