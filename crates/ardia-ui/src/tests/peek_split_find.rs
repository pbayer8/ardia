use std::ops::Deref;
use std::sync::Arc;

use ardia_state::actions::PageUpdate;
use ardia_state::model::Orientation;
use ardia_state::settings::{PeekButtons, SettingsPatch};
use ardia_state::splits::SplitSide;
use ardia_state::tabs::FindState;
use ardia_state::windows::{Popover, WindowKind};
use ardia_state::{Action, TabId, WindowId};
use gpui::{
    Bounds, Context, KeyDownEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, PinchEvent,
    Pixels, PlatformInput, Point, TestAppContext, TouchPhase, VisualTestContext, Window,
    WindowHandle, point,
};

use super::support::Browser;
use crate::content::peek_motion::PeekPhase;
use crate::content::split_view::{
    DropContext, DropRules, PaneDrop, PaneDropSide, drop_actions, drop_rules, pane_drop_target,
};
use crate::little_ardia::LittleArdiaWindowView;
use crate::mock::{HostCall, MockUiHost};
use crate::msg::{FindMsg, Msg};
use crate::popovers::context_menu::{MenuEntry, MenuItem};
use crate::scale::px;
use crate::window::browser_window::BrowserWindowView;
use crate::window::layout::Rect;
use crate::{OpenWindowTarget, UiHost, open_little_ardia_window};

struct Harness<'a> {
    b: Browser,
    cx: &'a mut TestAppContext,
}

impl Deref for Harness<'_> {
    type Target = Browser;
    fn deref(&self) -> &Browser {
        &self.b
    }
}

impl<'a> Harness<'a> {
    fn open(cx: &'a mut TestAppContext) -> Self {
        for w in cx.update(|cx| cx.windows()) {
            let _ = w.update(cx, |_, w, _| w.remove_window());
        }
        cx.run_until_parked();
        Self {
            b: Browser::open(cx),
            cx,
        }
    }

    fn act(&mut self, action: Action) {
        self.b.act(self.cx, action);
    }

    fn activate(&mut self, tab: &TabId) {
        self.act(Action::ActivateTab { tab: tab.clone() });
    }

    fn new_tab(&mut self, url: &str) -> TabId {
        self.b.new_tab(self.cx, url)
    }

    fn keys(&mut self, keys: &str) {
        self.b.keys(self.cx, keys);
    }

    fn typed(&mut self, text: &str) {
        self.b.typed(self.cx, text);
    }

    fn click(&mut self, sel: &'static str) {
        self.b.click(self.cx, sel);
    }

    fn bounds(&mut self, sel: &'static str) -> Option<Bounds<Pixels>> {
        self.b.bounds(self.cx, sel)
    }

    fn visual(&mut self) -> VisualTestContext {
        VisualTestContext::from_window(self.b.handle.into(), self.cx)
    }

    fn view<R>(&mut self, f: impl FnOnce(&BrowserWindowView) -> R) -> R {
        self.b.view(self.cx, f)
    }

    fn update<R>(
        &mut self,
        f: impl FnOnce(&mut BrowserWindowView, &mut Window, &mut Context<BrowserWindowView>) -> R,
    ) -> R {
        self.b.handle.update(self.cx, f).expect("open")
    }

    fn find_of(&self, tab: &TabId) -> FindState {
        self.state()
            .tab(tab.as_str())
            .expect("tab")
            .live
            .find
            .clone()
    }

    fn open_peek(&mut self, url: &str, source: Option<TabId>, ready: bool) -> Option<TabId> {
        let window = self.window.clone();
        self.act(Action::OpenPeek {
            window,
            url: url.into(),
            source,
        });
        if ready {
            self.b.open_peek_fully(self.cx);
            Some(
                self.state()
                    .shown_peek(self.window.as_str())
                    .expect("peek")
                    .tab_id
                    .clone(),
            )
        } else {
            None
        }
    }

    fn peek_open(&self) -> bool {
        self.state().shown_peek(self.window.as_str()).is_some()
    }

    fn peek_phase(&mut self) -> PeekPhase {
        self.view(|v| v.peek_motion.motion().phase())
    }

    fn cmd(&mut self, command: &str) {
        let window = self.window.clone();
        self.act(Action::SetPopover {
            window,
            popover: Some(Popover::Custom(format!("command:{command}"))),
        });
    }

    fn send(&mut self, msg: Msg) {
        self.update(|v, w, cx| v.handle(msg, w, cx));
        self.cx.run_until_parked();
    }

    fn drop_rules_for(&self, panes: &[(TabId, Rect)], dragged: &TabId) -> DropRules {
        let state = self.state();
        let window = state.window(self.window.as_str()).expect("window").clone();
        drop_rules(&DropContext::new(&state, &window), panes, dragged).expect("droppable")
    }

    fn drop_on(&mut self, dragged: &TabId, tab: &TabId, side: PaneDropSide) {
        for action in drop_actions(
            dragged,
            &PaneDrop {
                tab: tab.clone(),
                side,
            },
        ) {
            self.act(action);
        }
    }

    fn empty_split(&mut self, side: SplitSide) -> TabId {
        let window = self.window.clone();
        self.act(Action::OpenSplitPane {
            window,
            side,
            url: None,
        });
        self.b.redraw(self.cx);
        self.active()
    }

    fn open_pane(&mut self, url: &str) {
        let window = self.window.clone();
        self.send(Msg::Store(Action::OpenSplitPane {
            window,
            side: SplitSide::Right,
            url: Some(url.into()),
        }));
    }

    fn panes_of(&self, tab: &TabId) -> Vec<TabId> {
        self.state()
            .split_of(tab.as_str())
            .expect("split")
            .tab_ids()
    }

    fn hover_pane(&mut self, tab: &TabId) {
        let pos = self
            .bounds(split_sel("split-pane", tab))
            .expect("pane")
            .center();
        let mut v = self.visual();
        v.simulate_mouse_move(pos, None, Modifiers::none());
        v.run_until_parked();
        self.b.redraw(self.cx);
    }
}

fn split_sel(prefix: &str, tab: &TabId) -> &'static str {
    Box::leak(format!("{prefix}:{}", tab.as_str()).into_boxed_str())
}

fn split_two(cx: &mut TestAppContext) -> (Harness<'_>, TabId, TabId) {
    let mut h = Harness::open(cx);
    let first = h.active();
    let second = h.new_tab("https://second.example");
    h.act(Action::SplitTabs {
        tabs: vec![first.clone(), second.clone()],
        orientation: Orientation::Horizontal,
    });
    (h, first, second)
}

fn empty_right(cx: &mut TestAppContext) -> (Harness<'_>, TabId, TabId) {
    let mut h = Harness::open(cx);
    let first = h.active();
    let empty = h.empty_split(SplitSide::Right);
    (h, first, empty)
}

fn three_pane_split(cx: &mut TestAppContext) -> Harness<'_> {
    let mut h = Harness::open(cx);
    h.open_pane("https://b.example");
    h.open_pane("https://c.example");
    assert_eq!(h.panes_of(&h.active()).len(), 3);
    h
}

fn open_little_ardia(
    cx: &mut TestAppContext,
    url: &str,
    prepare: impl FnOnce(&MockUiHost, &WindowId),
) -> (
    Arc<MockUiHost>,
    WindowId,
    WindowHandle<LittleArdiaWindowView>,
) {
    cx.update(crate::bind_global_keybindings);
    let host = MockUiHost::fresh();
    let little = host
        .open_window(WindowKind::LittleArdia, Some(url))
        .expect("little");
    prepare(&host, &little);
    let shared: Arc<dyn UiHost> = host.clone();
    let target = OpenWindowTarget {
        window_id: little.clone(),
        ..OpenWindowTarget::default()
    };
    let handle = cx
        .update(|cx| open_little_ardia_window(shared, target, cx))
        .expect("little ardia")
        .downcast::<LittleArdiaWindowView>()
        .expect("little view");
    cx.run_until_parked();
    (host, little, handle)
}

fn pinch_at(v: &mut VisualTestContext, at: Point<Pixels>, phase: TouchPhase, delta: f32) -> bool {
    v.simulate_mouse_move(at, None, Modifiers::none());
    let ev = PinchEvent {
        position: at,
        delta,
        modifiers: Modifiers::none(),
        phase,
        ..Default::default()
    };
    let prop = v.update(|w, cx| w.dispatch_event(PlatformInput::Pinch(ev), cx).propagate);
    v.run_until_parked();
    prop
}

fn flat_items(entries: &[MenuEntry]) -> Vec<MenuItem> {
    entries
        .iter()
        .flat_map(|e| match e {
            MenuEntry::Item(item) => vec![item.clone()],
            MenuEntry::Submenu(sub) => flat_items(&sub.children),
            _ => Vec::new(),
        })
        .collect()
}

fn peek_page_shape(
    cx: &mut TestAppContext,
    frame: u8,
) -> (gpui::Corners<Pixels>, gpui::Corners<Pixels>) {
    let mut h = Harness::open(cx);
    h.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("pageFrame", frame),
        from_sync: false,
    });
    let src = h.active();
    let peeked = h
        .open_peek("https://peek.example/frameless", Some(src), true)
        .expect("peek");
    let ptr = std::ptr::NonNull::<u8>::dangling().as_ptr().cast();
    h.host.set_native_views(
        peeked.clone(),
        Some(ardia_engine::NativeViewHandle(ptr)),
        None,
    );
    h.b.redraw(h.cx);
    h.b.handle
        .read_with(&*h.cx, |v, cx| {
            (
                v.natives.corners(&peeked, cx).expect("mounted"),
                v.natives.hole_of(&peeked, cx).expect("mounted"),
            )
        })
        .expect("open")
}

#[gpui::test]
fn find_steps_only_on_enter_and_reopens_from_find_next(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx);
    let tab = h.active();
    h.keys("cmd-g");
    assert!(h.find_of(&tab).open && h.bounds("find-bar").is_some());
    h.typed("docs");
    assert_eq!(h.find_of(&tab).active, 1);
    h.keys("down");
    h.keys("up");
    assert_eq!(h.find_of(&tab).active, 1);
    h.keys("enter");
    assert_eq!(h.find_of(&tab).active, 2);
    let w = h.bounds("find-bar").expect("bar").size.width;
    assert_eq!(w, px(crate::content::find_bar::FIND_WIDTH));
}

#[gpui::test]
fn peek_bar_scrim_corners_and_click_origin_work_end_to_end(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx);
    let source = h.active();
    h.open_peek("https://peek.example/page", Some(source.clone()), false);
    assert!(h.bounds("peek-bar").is_some() && h.bounds("peek-side-buttons").is_none());
    let (card, page) = (
        h.bounds("peek-card").expect("card"),
        h.bounds("peek-page").expect("page"),
    );
    assert!(page.origin.y > card.origin.y);
    h.click("peek-split");
    assert!(!h.peek_open());
    let state = h.state();
    let split = state.split_of(source.as_str()).expect("split");
    let peeked = h.active();
    assert!(split.pane_count() == 2 && peeked != source && split.contains(peeked.as_str()));

    let (c, hole) = peek_page_shape(cx, 0);
    let r = px(crate::little_ardia::small_chrome::SMALL_WINDOW_RADIUS);
    let z = px(0.);
    assert_eq!((c.bottom_left, c.bottom_right, c.top_left), (r, r, z));
    assert_eq!(
        (
            hole.bottom_left,
            hole.bottom_right,
            hole.top_left,
            hole.top_right
        ),
        (r, r, z, z)
    );
    for frame in [4, 9] {
        assert_eq!(peek_page_shape(cx, frame).1, gpui::Corners::default());
    }

    let mut h = Harness::open(cx);
    h.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("peekButtons", "right"),
        from_sync: false,
    });
    assert_eq!(h.state().settings.peek_buttons, PeekButtons::Right);
    h.open_peek("https://peek.example", None, false);
    let (side, card) = (
        h.bounds("peek-side-buttons").expect("side"),
        h.bounds("peek-card").expect("card"),
    );
    assert!(side.origin.x > card.origin.x + card.size.width);
    h.b.open_peek_fully(h.cx);
    let scrim = h.bounds("peek-scrim").expect("scrim").origin + point(px(4.), px(4.));
    let mut v = h.visual();
    v.simulate_click(scrim, Modifiers::none());
    v.run_until_parked();
    h.b.settle_peek(h.cx);
    assert!(h.bounds("peek-overlay").is_none());

    let mut h = Harness::open(cx);
    for (click_px, expected) in [
        ([240.0, f32::NAN], None),
        ([240.0, 96.0], Some([240.0, 96.0])),
    ] {
        let (window, source) = (h.window.clone(), Some(h.active()));
        h.act(Action::OpenPeekAt {
            window,
            url: "https://peek.example".into(),
            source,
            click_px,
        });
        assert_eq!(
            h.state()
                .shown_peek(h.window.as_str())
                .expect("peek")
                .click_px,
            expected
        );
        if expected.is_none() {
            h.keys("escape");
        }
    }
    assert!(h.bounds("peek-overlay").is_some());
}

#[gpui::test]
fn pane_drops_split_stack_move_and_cancel_cleanly(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx);
    let first = h.active();
    let second = h.new_tab("https://second.example");
    h.activate(&first);
    let rules = h.drop_rules_for(
        &[(first.clone(), Rect::new(0.0, 0.0, 1000.0, 600.0))],
        &second,
    );
    assert!(!rules.sides.contains(&PaneDropSide::Center));
    h.drop_on(&second, &first, PaneDropSide::Left);
    let state = h.state();
    let split = state.split_of(first.as_str()).expect("split");
    assert_eq!(split.tab_ids(), vec![second.clone(), first]);
    assert_eq!(
        (split.orientation, h.active()),
        (Orientation::Horizontal, second)
    );
    assert!(h.bounds("split-focus-ring").is_some() && h.bounds("split-handle-0").is_some());

    let (mut h, first, second) = split_two(cx);
    let third = h.new_tab("https://third.example");
    h.drop_on(&third, &second, PaneDropSide::Bottom);
    let state = h.state();
    let split = state.split_of(first.as_str()).expect("split");
    assert_eq!(
        (split.orientation, split.pane_count()),
        (Orientation::Horizontal, 3)
    );
    assert!(split.is_stacked(third.as_str()) && h.active() == third);

    let (mut h, first, second) = split_two(cx);
    let panes = [
        (first.clone(), Rect::new(0.0, 0.0, 500.0, 600.0)),
        (second.clone(), Rect::new(504.0, 0.0, 500.0, 600.0)),
    ];
    let rules = h.drop_rules_for(&panes, &first);
    assert!(rules.sides.contains(&PaneDropSide::Center));
    let hit = pane_drop_target(&rules.candidates, 990.0, 300.0, None, rules.sides).expect("hit");
    assert_eq!(hit.side, PaneDropSide::Right);
    h.drop_on(&first, &hit.tab, hit.side);
    assert_eq!(h.panes_of(&first), vec![second, first]);
    let swap = pane_drop_target(&rules.candidates, 754.0, 300.0, None, rules.sides).expect("hit");
    assert_eq!(swap.side, PaneDropSide::Center);

    let (mut h, first, second) = split_two(cx);
    h.activate(&first);
    let look = crate::content::pane_drag::PaneButtonLook {
        size: 30.0,
        radius: 7.0,
        glyph: crate::primitives::icons::Icon::Split,
        glyph_size: 13.0,
        fill: gpui::black(),
        ink: gpui::white(),
    };
    let down = MouseDownEvent {
        button: MouseButton::Left,
        position: point(px(400.), px(20.)),
        modifiers: Modifiers::none(),
        click_count: 1,
        first_mouse: false,
    };
    let f = first.clone();
    h.update(|_, w, cx| crate::content::pane_drag::press(f, look, &down, w, cx));
    h.cx.run_until_parked();
    assert!(h.bounds("pane-drag-layer").is_some());
    let dest = point(px(1100.), px(400.));
    let mut v = h.visual();
    v.simulate_mouse_move(dest, Some(MouseButton::Left), Modifiers::none());
    v.run_until_parked();
    assert!(h.bounds("pane-drag-ghost").is_some());
    h.keys("escape");
    assert!(h.bounds("pane-drag-ghost").is_none());
    let mut v = h.visual();
    v.simulate_mouse_up(dest, MouseButton::Left, Modifiers::none());
    v.run_until_parked();
    assert_eq!(h.panes_of(&first), vec![first, second]);
}

#[gpui::test]
fn little_ardia_history_actions_and_pinch_work_end_to_end(cx: &mut TestAppContext) {
    let (_host, _little, handle) =
        open_little_ardia(cx, "https://news.example/story", |host, little| {
            let tab = host
                .store()
                .snapshot()
                .active_tab(little.as_str())
                .expect("tab")
                .id
                .clone();
            let steps = ["https://news.example/", "https://news.example/story"]
                .iter()
                .enumerate()
                .map(|(i, u)| crate::window::page_overlays::NavigationStep {
                    url: (*u).into(),
                    title: format!("Page {i}"),
                    current: i == 1,
                })
                .collect();
            host.stage(|s| {
                s.navigation.insert(tab.clone(), steps);
            });
            host.dispatch(Action::UpdatePage {
                tab,
                update: PageUpdate {
                    can_go_back: Some(true),
                    ..Default::default()
                },
            });
        });
    let mut v = VisualTestContext::from_window(handle.into(), cx);
    v.run_until_parked();
    let x = |v: &mut VisualTestContext, s| {
        crate::scale::logical_point(v.debug_bounds(s).expect(s).origin).0
    };
    let back = v.debug_bounds("little-back").expect("back");
    let copy = v.debug_bounds("little-copy").expect("copy");
    let (bx, fx, ax, cx_pos, ox) = (
        x(&mut v, "little-back"),
        x(&mut v, "little-forward"),
        x(&mut v, "little-ardia-address"),
        x(&mut v, "little-copy"),
        x(&mut v, "little-open"),
    );
    assert_eq!(bx, crate::little_ardia::nav_left());
    assert_eq!(fx - bx, crate::little_ardia::nav_pitch());
    assert_eq!(ax, crate::little_ardia::field_left());
    assert_eq!(ox - cx_pos, 30.0);
    assert!(v.debug_bounds("little-profile").is_none() && v.debug_bounds("history-menu").is_none());
    v.simulate_mouse_down(back.center(), MouseButton::Right, Modifiers::none());
    v.simulate_mouse_up(back.center(), MouseButton::Right, Modifiers::none());
    v.run_until_parked();
    assert!(v.debug_bounds("history-item-0").is_some());
    v.simulate_keystrokes("escape");
    v.run_until_parked();
    assert!(v.debug_bounds("history-menu").is_none());
    v.simulate_click(copy.center(), Modifiers::none());
    v.run_until_parked();
    assert_eq!(
        v.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("https://news.example/story")
    );

    let (host, little, handle) = open_little_ardia(cx, "https://news.example/pinch", |_, _| {});
    let mut v = VisualTestContext::from_window(handle.into(), cx);
    v.run_until_parked();
    let center = v.debug_bounds("little-ardia-card").expect("card").center();
    for (p, d) in [
        (TouchPhase::Started, 0.0),
        (TouchPhase::Moved, 0.2),
        (TouchPhase::Moved, 0.15),
        (TouchPhase::Ended, 0.0),
    ] {
        assert!(!pinch_at(&mut v, center, p, d));
    }
    assert!(host.calls().contains(&HostCall::LittleToMain(little)));
}

#[gpui::test]
fn empty_split_panes_suggest_tabs_measure_rows_and_close_on_escape(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx);
    let first = h.active();
    let other = h.new_tab("https://other.example");
    h.activate(&first);
    let empty = h.empty_split(SplitSide::Right);
    assert!(h.bounds("split-empty").is_some() && empty != first);
    assert_eq!(
        crate::content::split_empty::split_suggestions(&h.state(), &empty),
        vec![other.clone()]
    );
    h.act(Action::ReplaceSplitPane {
        pane: empty.clone(),
        tab: other.clone(),
    });
    assert!(h.state().tab(empty.as_str()).is_none());
    assert_eq!(
        (h.panes_of(&first), h.active()),
        (vec![first, other.clone()], other)
    );

    for refocus in ["immediate", "split-row-click", "store-activate"] {
        let (mut h, first, empty) = empty_right(cx);
        match refocus {
            "immediate" => {}
            "split-row-click" => {
                h.b.settle_rows(h.cx);
                h.click(split_sel("split-pane", &first));
                assert_eq!(h.active(), first);
                h.click(split_sel("split-pane", &empty));
                assert_eq!(h.active(), empty);
            }
            "store-activate" => {
                h.activate(&first);
                h.activate(&empty);
                h.b.redraw(h.cx);
            }
            _ => unreachable!(),
        }
        h.keys("escape");
        let state = h.state();
        assert!(
            state.tab(empty.as_str()).is_none() && state.split_of(first.as_str()).is_none(),
            "{refocus}"
        );
        assert_eq!(h.active(), first, "{refocus}");
    }

    for wait_gap in [true, false] {
        let (mut h, _, empty) = empty_right(cx);
        h.typed("abc");
        h.keys("escape");
        assert!(h.state().tab(empty.as_str()).is_some());
        if wait_gap {
            h.cx.executor()
                .advance_clock(crate::primitives::field_keys::HELD_ESCAPE_GAP);
        } else {
            let mut v = h.visual();
            v.simulate_event(KeyDownEvent {
                keystroke: Keystroke::parse("escape").expect("escape"),
                is_held: true,
                prefer_character_input: false,
            });
            v.run_until_parked();
            assert!(h.state().tab(empty.as_str()).is_some());
        }
        h.keys("escape");
        assert!(h.state().tab(empty.as_str()).is_none());
    }

    let mut h = Harness::open(cx);
    let empty = h.empty_split(SplitSide::Bottom);
    let (fits, pane, bar) = h.view(|v| {
        let layout = v.layout.expect("layout");
        let page = layout.page();
        let pane = v.active_pane(page, &empty);
        let bar = ardia_theme::layout::toolbar::row(v.state.settings.compact_toolbar).height;
        assert!(pane.y > page.y && layout.toolbar > 0.0);
        (v.split_empty_fits(&empty), pane, bar)
    });
    assert_eq!(
        fits,
        crate::content::split_empty::rows_that_fit(pane.h - bar)
    );
    if bar >= crate::content::split_empty::SPLIT_ROW_HEIGHT && fits > 0 {
        assert!(fits < crate::content::split_empty::rows_that_fit(pane.h));
    }
}

#[gpui::test]
fn find_and_replace_asks_the_page_and_keeps_drafts_per_tab(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx);
    let tab = h.active();
    h.send(Msg::Find(FindMsg::OpenReplace));
    h.typed("docs");
    assert!(h.bounds("find-replace-all").is_some());
    h.click("find-replace-all");
    let expected = HostCall::Replace {
        tab,
        query: "docs".into(),
        replacement: String::new(),
        all: true,
    };
    assert!(h.host.calls().contains(&expected));

    let mut h = Harness::open(cx);
    let first = h.active();
    let set_draft = |h: &mut Harness<'_>, text: &str| {
        h.update(|v, _, cx| {
            v.replace_input
                .update(cx, |i, cx| i.set_text(text, false, cx))
        });
    };
    let draft =
        |h: &mut Harness<'_>| h.update(|v, _, cx| v.replace_input.read(cx).text().to_owned());
    h.send(Msg::Find(FindMsg::OpenReplace));
    set_draft(&mut h, "swapped");
    h.send(Msg::FindIn(first, FindMsg::Close));
    h.send(Msg::Find(FindMsg::OpenReplace));
    assert_eq!(draft(&mut h), "");
    set_draft(&mut h, "only here");
    let second = h.new_tab("https://example.com/other");
    h.activate(&second);
    h.send(Msg::Find(FindMsg::OpenReplace));
    assert_eq!(draft(&mut h), "");
}

#[test]
fn replace_notes_and_little_pinch_thresholds_match_spec() {
    use crate::host::ReplaceNote;
    for (ed, count, all, exp) in [
        (false, 0, false, Some(("Not in a text field", true))),
        (true, 1, false, None),
        (true, 3, true, Some(("3 replaced", false))),
        (true, 0, false, Some(("No matches", true))),
    ] {
        assert_eq!(
            ReplaceNote::of(ed, count, all, 5).map(|n| (n.text, n.error)),
            exp.map(|(t, e)| (t.to_owned(), e))
        );
    }
    let note = ReplaceNote::of(true, 0, true, 1000).expect("note");
    assert!(note.shown_at(1000) && note.shown_at(3199) && !note.shown_at(3200));

    let host = MockUiHost::fresh();
    let little = host
        .open_window(WindowKind::LittleArdia, Some("https://news.example"))
        .expect("w");
    let (mut leaving, mut zoom) = (false, crate::little_ardia::gestures::LittleZoom::default());
    let mut motion = crate::little_ardia::LittlePinch {
        host: host.clone(),
        window: little.clone(),
        full_screen: false,
        reduce: false,
        leaving: &mut leaving,
        zoom: &mut zoom,
        now: std::time::Instant::now(),
    };
    crate::primitives::pinch::pinch_step(&mut motion, TouchPhase::Started, 0.0);
    crate::primitives::pinch::pinch_step(&mut motion, TouchPhase::Ended, 0.1);
    assert!(
        !host
            .calls()
            .contains(&HostCall::LittleToMain(little.clone()))
    );
    crate::primitives::pinch::pinch_step(&mut motion, TouchPhase::Ended, 0.35);
    assert!(host.calls().contains(&HostCall::LittleToMain(little)));
}

#[gpui::test]
fn peek_pinch_consumes_over_card_and_settles_when_ending_off_card(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx);
    h.open_peek("https://pinch.example", None, false);
    let card = h.bounds("peek-card").expect("card").center();
    let mut v = h.visual();
    assert!(pinch_at(&mut v, card, TouchPhase::Started, 0.0));
    pinch_at(&mut v, card, TouchPhase::Ended, 0.0);
    h.b.open_peek_fully(h.cx);
    let card = h.bounds("peek-card").expect("card").center();
    let corner = h.bounds("peek-scrim").expect("scrim").origin + point(px(4.), px(4.));
    let mut v = h.visual();
    assert!(pinch_at(&mut v, corner, TouchPhase::Started, 0.0));
    pinch_at(&mut v, corner, TouchPhase::Ended, 0.0);
    assert!(!pinch_at(&mut v, card, TouchPhase::Started, 0.0));
    assert_eq!(h.peek_phase(), PeekPhase::Gesture);
    let mut v = h.visual();
    assert!(!pinch_at(&mut v, card, TouchPhase::Moved, -0.1));
    assert!(!pinch_at(&mut v, card, TouchPhase::Ended, 0.0));
    assert_eq!(h.peek_phase(), PeekPhase::Settling);

    let mut h = Harness::open(cx);
    h.open_peek("https://pinch-off.example", None, true);
    let card = h.bounds("peek-card").expect("card");
    let corner = card.origin + point(px(3.), px(3.));
    let mut v = h.visual();
    assert!(!pinch_at(&mut v, card.center(), TouchPhase::Started, 0.0));
    assert!(!pinch_at(&mut v, card.center(), TouchPhase::Moved, -0.2));
    h.b.redraw(h.cx);
    let (rest, shown) = h.view(|v| {
        let g = *v.peek_motion.motion().geometry().expect("stage");
        (g.card, v.peek_motion.frame().expect("frame").shown_card(&g))
    });
    assert!(shown.w < rest.w && !shown.contains(rest.x + 3.0, rest.y + 3.0));
    let mut v = h.visual();
    assert!(!pinch_at(&mut v, corner, TouchPhase::Ended, 0.0));
    assert_eq!(h.peek_phase(), PeekPhase::Settling);
    h.b.open_peek_fully(h.cx);
    assert_eq!(h.peek_phase(), PeekPhase::Open);
}

#[gpui::test]
fn split_row_close_limits_and_toolbar_flip_work_end_to_end(cx: &mut TestAppContext) {
    let (mut h, first, empty) = empty_right(cx);
    h.b.settle_rows(h.cx);
    h.hover_pane(&first);
    assert!(h.bounds(split_sel("split-pane-close", &first)).is_some());
    assert!(h.bounds(split_sel("split-pane-close", &empty)).is_none());
    h.click(split_sel("split-pane-close", &first));
    let state = h.state();
    assert!(state.tab(first.as_str()).is_none() && state.tab(empty.as_str()).is_some());

    let (mut h, first, empty) = empty_right(cx);
    let other = h.new_tab("https://other.example/");
    h.act(Action::ReplaceSplitPane {
        pane: empty,
        tab: other.clone(),
    });
    h.b.settle_rows(h.cx);
    h.hover_pane(&other);
    let close = h
        .bounds(split_sel("split-pane-close", &other))
        .expect("close")
        .center();
    let mut v = h.visual();
    v.simulate_click(close, Modifiers::alt());
    v.run_until_parked();
    let state = h.state();
    assert!(state.tab(other.as_str()).is_some() && state.split_of(first.as_str()).is_none());

    let mut h = three_pane_split(cx);
    h.open_pane("https://d.example");
    assert_eq!(h.panes_of(&h.active()).len(), 3);
    let state = h.state();
    let list = &state.window(h.window.as_str()).expect("w").chrome.toasts;
    assert_eq!(list.len(), 1);
    assert_eq!(
        list[0].message,
        "Cannot Add New Pane\nSplit View can show up to 3 tabs at once."
    );

    let mut h = three_pane_split(cx);
    for cmd in ["openSplitPane", "openSplitPaneBelow"] {
        h.update(|v, w, cx| v.run_command(cmd, w, cx));
        h.cx.run_until_parked();
    }
    assert_eq!(h.panes_of(&h.active()).len(), 3);
    let state = h.state();
    let list = &state.window(h.window.as_str()).expect("w").chrome.toasts;
    assert!(
        !list.is_empty()
            && list
                .iter()
                .all(|t| t.message.starts_with("Cannot Add New Pane"))
    );

    let mut h = Harness::open(cx);
    let first = h.active();
    h.open_pane("https://b.example");
    let state = h.state();
    let split = state.split_of(first.as_str()).expect("split");
    let (mut reversed, orientation) = (split.tab_ids(), split.orientation);
    reversed.reverse();
    let entries = crate::content::toolbar_menus::split_menu(&state, &h.window, &first);
    let flip = flat_items(&entries)
        .into_iter()
        .find(|i| i.key.as_ref() == "flip")
        .expect("flip");
    assert_eq!(flip.title.as_ref(), "Flip Split View");
    for msg in flip.msgs {
        h.send(msg);
    }
    let state = h.state();
    let after = state.split_of(first.as_str()).expect("split");
    assert_eq!(
        (after.tab_ids(), after.orientation),
        (reversed, orientation)
    );
}

#[gpui::test]
#[cfg(target_os = "macos")]
fn the_mac_split_shortcuts_open_splits_through_the_keymap(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx);
    let first = h.active();
    h.keys("cmd-\\");
    assert!(h.state().split_of(first.as_str()).is_none());
    h.keys("ctrl-shift-=");
    let state = h.state();
    let split = state.split_of(first.as_str()).expect("split");
    assert_eq!(
        (split.pane_count(), split.orientation),
        (2, Orientation::Horizontal)
    );
    h.keys("ctrl-shift--");
    let state = h.state();
    let split = state.split_of(first.as_str()).expect("split");
    assert_eq!(split.pane_count(), 3);
    assert!(split.slots.iter().any(|s| s.is_stack()) || split.orientation == Orientation::Vertical);

    let mut h = Harness::open(cx);
    h.keys("cmd-t");
    let empty = h.active();
    h.keys("ctrl-shift-=");
    assert!(h.state().split_of(empty.as_str()).is_some());
}

#[gpui::test]
fn peek_commands_close_promote_zoom_mute_and_find_act_on_the_peek(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx);
    h.open_peek("https://menu.example", None, true);
    h.cmd("openFile");
    assert!(h.peek_phase() == PeekPhase::Promoting && h.peek_open());
    let before = h.tab_count();
    h.b.settle_peek(h.cx);
    assert!(!h.peek_open() && h.tab_count() == before + 1);

    for via_menu in [true, false] {
        let mut h = Harness::open(cx);
        let under = h.new_tab("https://under-the-peek.example/");
        h.activate(&under);
        h.open_peek("https://peeked.example/", None, true);
        let before = h.tab_count();
        if via_menu {
            h.cmd("closeTab");
        } else {
            h.keys("cmd-w");
        }
        h.b.settle_peek(h.cx);
        assert!(!h.peek_open() && h.state().tab(under.as_str()).is_some());
        assert_eq!((h.active(), h.tab_count()), (under, before));
    }

    for over_new_tab in [false, true] {
        let mut h = Harness::open(cx);
        if over_new_tab {
            h.keys("cmd-t");
            assert!(h.view(|v| v.panel.is_hero()));
        }
        let peek_tab = h
            .open_peek("https://peek-find-esc.example/", None, true)
            .expect("peek");
        h.act(Action::SetFind {
            tab: peek_tab.clone(),
            find: FindState {
                open: true,
                query: "needle".into(),
                ..FindState::default()
            },
        });
        if over_new_tab {
            h.update(|v, w, cx| w.focus(&v.focus, cx));
            h.cx.run_until_parked();
        }
        h.keys("escape");
        h.b.settle_peek(h.cx);
        assert!(!h.find_of(&peek_tab).open && h.peek_open());
        if over_new_tab {
            assert!(!h.update(|v, w, cx| v.panel.input.read(cx).is_focused(w)));
        }
        h.keys("escape");
        h.b.settle_peek(h.cx);
        assert!(!h.peek_open());
    }

    let mut h = Harness::open(cx);
    let under = h.new_tab("https://under-zoom.example/");
    h.act(Action::SetZoom {
        tab: under.clone(),
        zoom: 1.25,
    });
    let peek = h
        .open_peek("https://peeked-zoom.example/", None, true)
        .expect("peek");
    h.cmd("zoomIn");
    let zoom = |h: &Harness<'_>, tab: &TabId| h.state().tab(tab.as_str()).expect("tab").zoom;
    assert!(zoom(&h, &peek) > 1.0 && zoom(&h, &under) == 1.25);
    assert!(super::a11y_scenes_browser::press(
        h.cx,
        h.handle.into(),
        gpui::accesskit::Role::Button,
        "Reset"
    ));
    assert_eq!((zoom(&h, &peek), zoom(&h, &under)), (1.0, 1.25));

    let mut h = Harness::open(cx);
    let under = h.new_tab("https://under-page-commands.example/");
    let other = h.new_tab("https://selected-too.example/");
    h.activate(&under);
    let peek = h
        .open_peek("https://peeked-page-commands.example/", None, true)
        .expect("peek");
    h.cmd("toggleMute");
    let state = h.state();
    assert!(
        state.tab(peek.as_str()).expect("peek").muted
            && !state.tab(under.as_str()).expect("under").muted
    );
    h.cmd("toggleMute:site");
    assert_eq!(
        h.state().settings.muted_sites,
        ["peeked-page-commands.example"]
    );
    let window = h.window.clone();
    h.act(Action::SelectTabs {
        window,
        tabs: vec![under, other],
    });
    h.cmd("copyUrl");
    let clip = h.cx.read_from_clipboard().and_then(|i| i.text());
    assert_eq!(
        clip.as_deref(),
        Some("https://peeked-page-commands.example/")
    );

    let mut h = Harness::open(cx);
    let source = h.active();
    let peeked = h
        .open_peek("https://peek.example/page", Some(source.clone()), true)
        .expect("peek");
    h.keys("cmd-f");
    h.typed("nee");
    h.typed("dle");
    assert!(
        h.find_of(&peeked).open && h.find_of(&peeked).query == "needle" && !h.find_of(&source).open
    );
    let (bar, page) = (
        h.bounds("find-bar").expect("bar"),
        h.bounds("peek-page").expect("page"),
    );
    assert!(page.contains(&bar.origin));
    h.visual()
        .simulate_resize(gpui::size(gpui::px(500.0), gpui::px(600.0)));
    h.b.redraw(h.cx);
    let (bar, page) = (
        h.bounds("find-bar").expect("bar"),
        h.bounds("peek-page").expect("page"),
    );
    assert!(bar.left() >= page.left() && bar.right() <= page.right());
    h.keys("escape");
    assert!(!h.find_of(&peeked).open && h.peek_open());
}
