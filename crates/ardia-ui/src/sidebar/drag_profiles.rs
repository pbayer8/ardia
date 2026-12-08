use std::sync::Arc;
use std::time::{Duration, Instant};

use ardia_state::{Action, ProfileId, TabId, WindowId};
use gpui::{App, Bounds, Pixels, Point, Window};

use crate::host::UiHost;
use crate::msg::{Emit, Msg};
use crate::sidebar::drag::{self, DragKind, DragState, with_drag};
use crate::window::chrome::TabDrag;

pub const PROFILE_HOLD_MS: u64 = 500;
pub const GHOST_OVER_PROFILES: f32 = 0.3;

#[derive(Clone)]
pub struct DotTarget {
    pub window: WindowId,
    pub profile: ProfileId,
    pub shown: ProfileId,
    pub index: usize,
    pub emit: Emit,
    pub host: Arc<dyn UiHost>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DotAim {
    pub changed: bool,
    pub hold_started: bool,
}

pub fn carries_profile(s: &DragState) -> bool {
    s.dragging.is_some()
        && s.lift.is_lifted()
        && s.home.is_some()
        && s.kind != Some(DragKind::Group)
        && !drag::drags_split(s)
}

pub fn aim_dot(s: &mut DragState, profile: &ProfileId, shown: &ProfileId, inside: bool) -> DotAim {
    if !carries_profile(s) {
        return DotAim {
            changed: false,
            hold_started: false,
        };
    }
    let over_before = s.over_profile.clone();
    let hold_before = s.profile_hold.as_ref().map(|(id, _)| id.clone());
    let mine = |id: Option<&ProfileId>| id == Some(profile);
    let mut hold_started = false;
    if inside {
        s.over_profile = Some(profile.clone());
        if profile != shown && !mine(hold_before.as_ref()) {
            s.profile_hold = Some((profile.clone(), Instant::now()));
            hold_started = true;
        }
    } else {
        if mine(s.over_profile.as_ref()) {
            s.over_profile = None;
        }
        if mine(hold_before.as_ref()) {
            s.profile_hold = None;
        }
    }
    let hold_after = s.profile_hold.as_ref().map(|(id, _)| id.clone());
    DotAim {
        changed: over_before != s.over_profile || hold_before != hold_after,
        hold_started,
    }
}

pub fn hold_ripe(s: &mut DragState, profile: &ProfileId, now: Instant) -> bool {
    let ripe = s.profile_hold.as_ref().is_some_and(|(id, since)| {
        id == profile
            && now.saturating_duration_since(*since) >= Duration::from_millis(PROFILE_HOLD_MS)
    });
    if ripe {
        s.profile_hold = None;
        s.profile_hop = Some(drag::ProfileHop::Icon(profile.clone()));
    }
    ripe
}

pub fn holding(window: &str, profile: &ProfileId) -> bool {
    with_drag(window, |s| {
        s.profile_hold.as_ref().is_some_and(|(id, _)| id == profile)
    })
}

pub fn drop_messages(s: &DragState, tab: &TabId, profile: &ProfileId) -> Vec<Msg> {
    if !carries_profile(s)
        || s.over_profile.as_ref() != Some(profile)
        || s.home.as_ref() == Some(profile)
    {
        return Vec::new();
    }
    let tabs = match s.subject.folder() {
        Some((_, members)) if !members.is_empty() => members.as_ref().clone(),
        _ if s.moving.contains(tab) => s.moving.to_vec(),
        _ => vec![tab.clone()],
    };
    vec![Msg::Store(Action::MoveTabsToProfile {
        tabs,
        profile: profile.clone(),
        before: None,
        background: false,
    })]
}

impl DotTarget {
    pub fn moved(
        &self,
        bounds: Bounds<Pixels>,
        pointer: Point<Pixels>,
        win: &mut Window,
        cx: &mut App,
    ) {
        let key = self.window.as_str().to_owned();
        let inside = bounds.contains(&pointer);
        let aim = with_drag(&key, |s| aim_dot(s, &self.profile, &self.shown, inside));
        if !aim.changed {
            return;
        }
        drag::retarget(&key, win, cx);
        win.refresh();
        if aim.hold_started {
            self.switch_after_hold(win, cx);
        }
    }

    fn switch_after_hold(&self, win: &mut Window, cx: &mut App) {
        let target = self.clone();
        win.spawn(cx, async move |cx| {
            cx.background_executor()
                .timer(Duration::from_millis(PROFILE_HOLD_MS))
                .await;
            let _ = cx.update(|window, cx| {
                let key = target.window.as_str().to_owned();
                if !with_drag(&key, |s| hold_ripe(s, &target.profile, Instant::now())) {
                    return;
                }
                target.host.haptic_alignment();
                crate::sidebar::footer::page_to_profile(
                    &target.window,
                    &target.profile,
                    target.index,
                    &target.emit,
                    window,
                    cx,
                );
            });
        })
        .detach();
    }

    pub fn dropped(&self, drag: &TabDrag, win: &mut Window, cx: &mut App) {
        let key = self.window.as_str().to_owned();
        let state = with_drag(&key, |s| s.clone());
        if state.dragging.is_none() {
            return;
        }
        let messages = drop_messages(&state, drag.dragged(), &self.profile);
        drag::end(&key);
        crate::press_telemetry::note_drag_ended(
            (!messages.is_empty()).then_some(crate::press_telemetry::SidebarDrop::ProfileIcon),
            !messages.is_empty(),
            state.lift.is_lifted(),
        );
        for msg in messages {
            self.emit.send(msg, win, cx);
        }
        win.refresh();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sidebar::drag::{DragSubject, LiftPhase};

    fn dragging(home: &str) -> DragState {
        let mut s = DragState::default();
        s.dragging = Some(TabId::new("t"));
        s.kind = Some(DragKind::Row);
        s.lift = LiftPhase::Lifted;
        s.home = Some(ProfileId::new(home));
        s
    }

    #[test]
    fn resting_on_another_profiles_dot_starts_a_hold_and_fades_the_ghost() {
        let mut s = dragging("a");
        let b = ProfileId::new("b");
        let a = ProfileId::new("a");
        let aim = aim_dot(&mut s, &b, &a, true);
        assert!(aim.changed && aim.hold_started);
        assert_eq!(s.over_profile.as_ref(), Some(&b));
        let again = aim_dot(&mut s, &b, &a, true);
        assert!(!again.changed && !again.hold_started);
        let left = aim_dot(&mut s, &b, &a, false);
        assert!(left.changed);
        assert!(s.over_profile.is_none() && s.profile_hold.is_none());
    }

    #[test]
    fn the_shown_profiles_own_dot_holds_nothing() {
        let mut s = dragging("a");
        let a = ProfileId::new("a");
        let aim = aim_dot(&mut s, &a, &a, true);
        assert!(aim.changed && !aim.hold_started);
        assert!(s.profile_hold.is_none());
        assert!(drop_messages(&s, &TabId::new("t"), &a).is_empty());
    }

    #[test]
    fn a_group_or_an_unlifted_press_never_reaches_the_dots() {
        let b = ProfileId::new("b");
        let a = ProfileId::new("a");
        let mut group = dragging("a");
        group.kind = Some(DragKind::Group);
        assert!(!aim_dot(&mut group, &b, &a, true).changed);
        let mut pressed = dragging("a");
        pressed.lift = LiftPhase::Pressed;
        assert!(!aim_dot(&mut pressed, &b, &a, true).changed);
    }

    #[test]
    fn a_profile_shown_mid_drag_is_tallied_by_what_switched_it() {
        use crate::press_telemetry::DragProfileHold;
        let mut s = dragging("a");
        let b = ProfileId::new("b");
        let c = ProfileId::new("c");
        aim_dot(&mut s, &b, &ProfileId::new("a"), true);
        let since = s.profile_hold.as_ref().map(|(_, at)| *at).expect("held");
        assert!(hold_ripe(&mut s, &b, since + Duration::from_millis(500)));
        assert_eq!(
            drag::profile_shown(&mut s, &b),
            Some(drag::ProfileSwitchOrigin::Hold(DragProfileHold::Icon))
        );
        assert_eq!(
            drag::profile_shown(&mut s, &c),
            Some(drag::ProfileSwitchOrigin::Direct)
        );
        s.profile_hop = Some(drag::ProfileHop::Icon(b.clone()));
        assert_eq!(
            drag::profile_shown(&mut s, &c),
            Some(drag::ProfileSwitchOrigin::Direct)
        );
        s.profile_hop = Some(drag::ProfileHop::Edge);
        assert_eq!(
            drag::profile_shown(&mut s, &c),
            Some(drag::ProfileSwitchOrigin::Hold(DragProfileHold::Edge))
        );
        let mut idle = DragState::default();
        idle.profile_hop = Some(drag::ProfileHop::Edge);
        assert_eq!(drag::profile_shown(&mut idle, &c), None);
        assert!(idle.profile_hop.is_none());
    }

    #[test]
    fn the_hold_ripens_after_half_a_second_once() {
        let mut s = dragging("a");
        let b = ProfileId::new("b");
        aim_dot(&mut s, &b, &ProfileId::new("a"), true);
        let since = s.profile_hold.as_ref().map(|(_, at)| *at).expect("held");
        assert!(!hold_ripe(&mut s, &b, since + Duration::from_millis(499)));
        assert!(hold_ripe(&mut s, &b, since + Duration::from_millis(500)));
        assert!(!hold_ripe(&mut s, &b, since + Duration::from_millis(900)));
    }

    #[test]
    fn letting_go_on_another_profiles_dot_moves_the_tab_or_the_whole_folder_there() {
        let mut s = dragging("a");
        let b = ProfileId::new("b");
        aim_dot(&mut s, &b, &ProfileId::new("a"), true);
        let tab = TabId::new("t");
        match drop_messages(&s, &tab, &b).as_slice() {
            [Msg::Store(Action::MoveTabsToProfile { tabs, profile, .. })] => {
                assert_eq!(tabs, &vec![tab.clone()]);
                assert_eq!(profile, &b);
            }
            other => panic!("unexpected {other:?}"),
        }
        s.subject = DragSubject::Folder {
            id: "f".into(),
            members: std::rc::Rc::new(vec![TabId::new("x"), TabId::new("y")]),
        };
        match drop_messages(&s, &tab, &b).as_slice() {
            [Msg::Store(Action::MoveTabsToProfile { tabs, .. })] => assert_eq!(tabs.len(), 2),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn letting_a_selection_go_on_another_profiles_dot_moves_every_selected_tab() {
        let mut s = dragging("a");
        let b = ProfileId::new("b");
        let (lead, other) = (TabId::new("t"), TabId::new("u"));
        s.moving = std::rc::Rc::new(vec![lead.clone(), other.clone()]);
        aim_dot(&mut s, &b, &ProfileId::new("a"), true);
        match drop_messages(&s, &lead, &b).as_slice() {
            [Msg::Store(Action::MoveTabsToProfile { tabs, .. })] => {
                assert_eq!(tabs, &vec![lead.clone(), other]);
            }
            other => panic!("unexpected {other:?}"),
        }
    }
}
