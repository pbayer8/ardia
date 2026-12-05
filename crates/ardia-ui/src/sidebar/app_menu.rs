use ardia_state::BrowserState;
use ardia_state::commands::Command;
use ardia_state::shortcuts::Platform;

use crate::keybindings::hint;
use crate::msg::{MenuTarget, Msg};
use crate::popovers::context_menu::{MenuEntry, MenuItem};
use crate::primitives::controls::IconButton;
use crate::primitives::icons::Icon;
use crate::window::chrome::Chrome;

pub fn shown_on(platform: Platform) -> bool {
    !platform.is_mac()
}

pub fn button(c: &Chrome, size: f32, radius: f32, glyph: f32) -> IconButton {
    let emit = c.emit.clone();
    IconButton::new("app-menu-button", Icon::Ellipsis, c.p)
        .square(size, radius)
        .glyph(glyph)
        .tooltip("Menu", c.p)
        .on_click(move |event, window, cx| {
            emit.send(
                Msg::Menu(Some((MenuTarget::App, event.position()))),
                window,
                cx,
            )
        })
}

fn item(state: &BrowserState, command: Command, symbol: &'static str) -> MenuEntry {
    let id = command.id();
    MenuItem::new(id, command.title(None))
        .symbol(symbol)
        .shortcut(hint(state, id))
        .msg(Msg::command(id))
        .entry()
}

pub fn app_menu(state: &BrowserState) -> Vec<MenuEntry> {
    vec![
        item(state, Command::NewTab, "plus.app"),
        item(state, Command::NewWindow, "macwindow.badge.plus"),
        item(state, Command::NewIncognitoWindow, "eyeglasses"),
        MenuEntry::Separator,
        item(state, Command::ShowHistory, "clock"),
        item(state, Command::Downloads, "arrow.down.circle"),
        item(state, Command::ManageExtensions, "puzzlepiece.extension"),
        MenuEntry::Separator,
        item(state, Command::FindInPage, "magnifyingglass"),
        item(state, Command::Print, "printer"),
        MenuEntry::Separator,
        item(state, Command::OpenSettings, "gearshape"),
        MenuEntry::submenu(
            "help",
            "Help",
            None,
            vec![
                item(state, Command::KeyboardShortcuts, "keyboard"),
                item(state, Command::ReleaseNotes, "sparkles"),
                item(state, Command::ReportProblem, "exclamationmark.triangle"),
            ],
        )
        .symbol("questionmark.circle"),
        MenuEntry::Separator,
        item(state, Command::Quit, "power"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commands(entries: &[MenuEntry]) -> Vec<String> {
        entries
            .iter()
            .flat_map(|entry| match entry {
                MenuEntry::Item(item) => vec![item.key.to_string()],
                MenuEntry::Submenu(sub) => commands(&sub.children),
                _ => Vec::new(),
            })
            .collect()
    }

    #[test]
    fn windows_and_linux_get_an_app_menu_with_settings_and_the_mac_keeps_its_menu_bar() {
        assert!(shown_on(Platform::Windows));
        assert!(shown_on(Platform::Linux));
        assert!(!shown_on(Platform::Mac));
        let listed = commands(&app_menu(&BrowserState::default()));
        for command in [
            Command::NewTab,
            Command::NewWindow,
            Command::NewIncognitoWindow,
            Command::OpenSettings,
            Command::ShowHistory,
            Command::Downloads,
            Command::ManageExtensions,
            Command::Quit,
        ] {
            assert!(
                listed.iter().any(|id| id == command.id()),
                "{} is missing from {listed:?}",
                command.id()
            );
        }
    }
}
