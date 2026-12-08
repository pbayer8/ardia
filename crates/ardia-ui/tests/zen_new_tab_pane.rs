use std::sync::Arc;

use ardia_state::windows::WindowKind;
use ardia_state::{Action, NewTab, TabId, WindowId};
use ardia_ui::chrome_slots::{self, Composition, Contribution, SlotId};
use ardia_ui::window::viewports::tab_viewport;
use ardia_ui::{
    BrowserWindowView, MockUiHost, OpenWindowTarget, UiHost, bind_global_keybindings,
    open_browser_window,
};
use gpui::{
    IntoElement, Modifiers, ParentElement, Styled, TestAppContext, VisualTestContext, WindowHandle,
    div,
};

struct Opened {
    host: Arc<MockUiHost>,
    window: WindowId,
    handle: WindowHandle<BrowserWindowView>,
}

impl Opened {
    fn open(cx: &mut TestAppContext) -> Opened {
        cx.update(bind_global_keybindings);
        let host = MockUiHost::fresh();
        let window = host
            .open_window(WindowKind::Main, Some("https://example.com/zen"))
            .expect("a window");
        let shared: Arc<dyn UiHost> = host.clone();
        let handle = cx
            .update(|cx| {
                open_browser_window(
                    shared,
                    OpenWindowTarget {
                        window_id: window.clone(),
                        ..OpenWindowTarget::default()
                    },
                    cx,
                )
            })
            .expect("the window opens")
            .downcast::<BrowserWindowView>()
            .expect("a browser window");
        handle
            .update(cx, |_, window, _| window.activate_window())
            .expect("the window is open");
        cx.run_until_parked();
        Opened {
            host,
            window,
            handle,
        }
    }

    fn active(&self) -> Option<TabId> {
        self.host
            .store()
            .snapshot()
            .active_tab(self.window.as_str())
            .map(|tab| tab.id.clone())
    }

    fn new_tab(&self, cx: &mut TestAppContext, url: &str) -> TabId {
        let outcome = self
            .host
            .store()
            .dispatch(Action::NewTab {
                window: self.window.clone(),
                tab: NewTab {
                    url: Some(url.to_owned()),
                    background: true,
                    ..NewTab::default()
                },
            })
            .expect("a new tab");
        cx.run_until_parked();
        outcome.tab.expect("a tab id")
    }

    fn settle(&self, cx: &mut TestAppContext) {
        for _ in 0..3 {
            self.handle
                .update(cx, |_, window, cx| {
                    window.refresh();
                    cx.notify();
                })
                .expect("the window is open");
            cx.run_until_parked();
        }
    }
}

#[gpui::test]
fn clicking_an_inactive_new_tab_pane_body_makes_it_the_active_tab(cx: &mut TestAppContext) {
    let opened = Opened::open(cx);
    let first = opened.active().expect("an active tab");
    let ntp = opened.new_tab(cx, "ardia://newtab");
    opened.settle(cx);
    assert_eq!(opened.active(), Some(first.clone()));
    let (left, right) = (first, ntp.clone());
    let root = cx.update(|cx| {
        chrome_slots::register(
            Contribution::new(
                "zen",
                SlotId::WindowRoot,
                Composition::Replace,
                move |_, _| {
                    div()
                        .flex()
                        .flex_row()
                        .size_full()
                        .child(div().flex_1().h_full().child(tab_viewport(left.clone())))
                        .child(div().flex_1().h_full().child(tab_viewport(right.clone())))
                        .into_any_element()
                },
            ),
            cx,
        )
    });
    opened.settle(cx);
    let report = opened
        .handle
        .read_with(cx, |view, _| view.viewport_report())
        .expect("the window is open");
    assert!(report.live.contains(&ntp), "{report:?}");

    let mut visual = VisualTestContext::from_window(opened.handle.into(), cx);
    let selector: &'static str = Box::leak(format!("tab-viewport:{ntp}").into_boxed_str());
    let pane = visual.debug_bounds(selector).expect("the new tab pane");
    visual.simulate_click(pane.center(), Modifiers::none());
    visual.run_until_parked();
    opened.settle(cx);
    assert_eq!(
        opened.active(),
        Some(ntp),
        "a click on a drawn pane activates its tab like a native page's focus does"
    );

    cx.update(|cx| assert!(root.dispose(cx)));
}
