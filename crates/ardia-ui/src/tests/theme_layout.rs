use ardia_state::Action;
use ardia_state::settings::SettingsPatch;
use gpui::TestAppContext;

use super::support::Browser;

fn look(doc: serde_json::Value) -> Option<ardia_theme::theme_look::ThemeLook> {
    let mut problems = Vec::new();
    let look = ardia_theme::theme_look::parse_look(
        "t.json",
        doc.as_object().expect("an object"),
        &mut problems,
    );
    assert!(problems.is_empty(), "{problems:?}");
    look
}

struct ThreadLook;

impl Drop for ThreadLook {
    fn drop(&mut self) {
        ardia_theme::theme_look::set_thread_look(ardia_theme::theme_look::ThreadLook::Inherit);
    }
}

fn wear(doc: serde_json::Value) -> ThreadLook {
    ardia_theme::theme_look::set_thread_look(ardia_theme::theme_look::ThreadLook::from_override(
        look(doc),
    ));
    ThreadLook
}

#[gpui::test]
fn a_themes_layout_hides_the_sidebar_parts_it_names(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::CreateProfile {
            name: "Work".into(),
            color: Some(ardia_theme::ProfileColor::Blue),
            icon: None,
        },
    );
    browser.redraw(cx);
    assert!(browser.bounds(cx, "new-tab-row").is_some());
    assert!(browser.bounds(cx, "profile-indicator").is_some());
    let _look = wear(serde_json::json!({"layout": {"hide": ["newTab", "profile"]}}));
    browser.redraw(cx);
    assert!(
        browser.bounds(cx, "new-tab-row").is_none(),
        "the New Tab row stayed"
    );
    assert!(
        browser.bounds(cx, "profile-indicator").is_none(),
        "the profile name stayed"
    );
}

#[gpui::test]
fn a_themes_layout_moves_the_sidebar_field_to_the_bottom_or_hides_it(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: SettingsPatch::new().set("addressBar", "sidebar"),
            from_sync: false,
        },
    );
    browser.redraw(cx);
    let top = browser
        .bounds(cx, "arc-address")
        .expect("the sidebar field");
    {
        let _look = wear(serde_json::json!({"layout": {"addressField": "bottom"}}));
        browser.redraw(cx);
        let bottom = browser
            .bounds(cx, "arc-address")
            .expect("the field at the bottom");
        let sidebar = browser.bounds(cx, "sidebar").expect("the sidebar");
        assert!(
            bottom.top() > top.top() + gpui::px(200.0)
                && bottom.bottom() <= sidebar.bottom() + gpui::px(0.5),
            "{bottom:?} isn't at the bottom of {sidebar:?} (it was at {top:?})"
        );
    }
    let _look = wear(serde_json::json!({"layout": {"hide": ["addressField"]}}));
    browser.redraw(cx);
    assert!(
        browser.bounds(cx, "arc-address").is_none(),
        "the hidden field still shows"
    );
}
