use ardia_state::{Action, GroupId, TabId};
use gpui::{Modifiers, TestAppContext, VisualTestContext};

use super::support::Browser;
use crate::sidebar::motion_clock;

const FRAME: std::time::Duration = std::time::Duration::from_micros(16_667);

struct Folder {
    browser: Browser,
    outside: TabId,
    members: Vec<TabId>,
    group: GroupId,
}

fn pinned_folder(cx: &mut TestAppContext) -> Folder {
    let browser = Browser::open(cx);
    let outside = browser.active();
    let members: Vec<TabId> = ["a", "b", "c"]
        .iter()
        .map(|name| browser.new_tab(cx, &format!("https://{name}.example/")))
        .collect();
    browser.act(
        cx,
        Action::GroupTabs {
            tabs: members.clone(),
            name: "Browsers".into(),
            pinned: true,
        },
    );
    let group = browser
        .state()
        .group_of(members[0].as_str())
        .expect("a pinned folder")
        .id
        .clone();
    browser.redraw(cx);
    browser.settle_rows(cx);
    Folder {
        browser,
        outside,
        members,
        group,
    }
}

impl Folder {
    fn press_minus(&self, cx: &mut TestAppContext) {
        self.browser.settle_rows(cx);
        let header = self
            .browser
            .bounds(cx, "group-header")
            .expect("the folder header is on screen");
        let mut visual = VisualTestContext::from_window(self.browser.handle.into(), cx);
        visual.simulate_mouse_move(header.center(), None, Modifiers::none());
        visual.run_until_parked();
        if !motion_clock::stepped() {
            motion_clock::step_by_hand();
        }
        let mut frames = 0;
        while self.browser.bounds(cx, "group-close").is_none() {
            assert!(frames < 60, "hovering the folder header shows its minus");
            motion_clock::advance(FRAME);
            self.browser.redraw(cx);
            frames += 1;
        }
        self.browser.click(cx, "group-close");
        self.browser.settle_rows(cx);
    }

    fn open_members(&self) -> Vec<TabId> {
        let state = self.browser.state();
        self.members
            .iter()
            .filter(|t| state.tab(t.as_str()).is_some_and(|t| t.page.has_page()))
            .cloned()
            .collect()
    }

    fn collapsed(&self) -> bool {
        self.browser.state().groups[&self.group].collapsed
    }

    fn shows_row(&self, cx: &mut TestAppContext, tab: &TabId) -> bool {
        self.browser
            .bounds(cx, super::support::tab_row_selector(tab))
            .is_some()
    }
}

#[gpui::test]
fn the_minus_unloads_and_folds_a_folder_whose_tabs_are_off_screen(cx: &mut TestAppContext) {
    let f = pinned_folder(cx);
    f.browser.act(
        cx,
        Action::ActivateTab {
            tab: f.outside.clone(),
        },
    );
    f.press_minus(cx);
    assert!(f.open_members().is_empty());
    assert!(f.collapsed());
    assert_eq!(f.browser.active(), f.outside);
    for tab in &f.members {
        assert!(!f.shows_row(cx, tab));
    }
}

#[gpui::test]
fn the_minus_folds_to_the_tab_on_screen_then_unloads_it(cx: &mut TestAppContext) {
    let f = pinned_folder(cx);
    let on_screen = f.members[0].clone();
    f.browser.act(
        cx,
        Action::ActivateTab {
            tab: on_screen.clone(),
        },
    );
    f.browser.act(
        cx,
        Action::SleepTabs {
            tabs: f.members[1..].to_vec(),
        },
    );
    f.press_minus(cx);
    assert!(f.collapsed(), "the first press folds the folder");
    assert_eq!(f.open_members(), vec![on_screen.clone()]);
    assert_eq!(f.browser.active(), on_screen);
    assert!(f.shows_row(cx, &on_screen));
    assert!(!f.shows_row(cx, &f.members[1]));
    f.press_minus(cx);
    assert!(
        f.open_members().is_empty(),
        "the second press unloads the tab on screen"
    );
    assert!(f.collapsed());
    assert!(!f.members.contains(&f.browser.active()));
    assert!(!f.shows_row(cx, &on_screen));
}

#[gpui::test]
fn the_top_strip_minus_folds_then_unloads_the_tab_on_screen_once_reopened(cx: &mut TestAppContext) {
    let f = pinned_folder(cx);
    f.browser.act(
        cx,
        Action::SetTabLayout {
            window: Some(f.browser.window.clone()),
            layout: ardia_state::model::TabLayout::Top,
        },
    );
    let on_screen = f.members[0].clone();
    f.browser.act(
        cx,
        Action::ActivateTab {
            tab: on_screen.clone(),
        },
    );
    f.browser.click(cx, "strip-group-close");
    assert!(f.collapsed(), "the first press folds the group");
    assert_eq!(f.open_members(), vec![on_screen.clone()]);
    assert_eq!(f.browser.active(), on_screen);
    f.browser.act(
        cx,
        Action::UpdateGroup {
            group: f.group.clone(),
            patch: ardia_state::GroupPatch {
                collapsed: Some(false),
                ..ardia_state::GroupPatch::default()
            },
        },
    );
    f.browser.click(cx, "strip-group-close");
    assert!(
        f.open_members().is_empty(),
        "a press on the reopened group unloads the tab on screen"
    );
    assert!(f.collapsed());
    assert!(!f.members.contains(&f.browser.active()));
}
