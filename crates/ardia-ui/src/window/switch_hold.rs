use std::time::{Duration, Instant};

use ardia_engine::PageFrame;
use ardia_state::TabId;
use gpui::{AnyElement, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, div};

pub const SWITCH_HOLD_MAX: Duration = Duration::from_millis(500);
pub const SWITCH_ACTIVATE_AFTER: Duration = Duration::from_millis(40);
pub const HELD_SUFFIX: &str = "#held";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwitchHold {
    pub outgoing: TabId,
    pub incoming: TabId,
    mark: u64,
    since: Instant,
    released: bool,
    ticket: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settled {
    Holding,
    Drawn,
    Gone,
    TimedOut,
}

pub fn held_slot(incoming: &TabId) -> TabId {
    TabId::new(format!("{incoming}{HELD_SUFFIX}"))
}

pub fn held_swap(live: AnyElement, held: AnyElement, incoming: &TabId) -> AnyElement {
    let arriving = div().absolute().inset_0().opacity(0.).child(live);
    let kept = div().absolute().inset_0().child(held);
    let shield = div()
        .id(SharedString::from(format!("switch-hold-shield:{incoming}")))
        .debug_selector(|| "switch-hold-shield".into())
        .absolute()
        .inset_0()
        .occlude();
    div()
        .relative()
        .size_full()
        .child(arriving)
        .child(kept)
        .child(shield)
        .into_any_element()
}

pub fn begin(
    shown_before: &[TabId],
    shown_now: &[TabId],
    outgoing_has_page: bool,
    incoming_frame: Option<PageFrame>,
    now: Instant,
) -> Option<SwitchHold> {
    let ([outgoing], [incoming]) = (shown_before, shown_now) else {
        return None;
    };
    if outgoing == incoming || !outgoing_has_page {
        return None;
    }
    let frame = incoming_frame.filter(|frame| frame.widget_hidden)?;
    Some(SwitchHold {
        outgoing: outgoing.clone(),
        incoming: incoming.clone(),
        mark: frame.mark,
        since: now,
        released: false,
        ticket: 0,
    })
}

impl SwitchHold {
    pub fn settle(&self, frame: Option<PageFrame>, now: Instant) -> Settled {
        match frame {
            None => Settled::Gone,
            Some(frame) if frame.mark != self.mark && !frame.widget_hidden => Settled::Drawn,
            Some(_) if now.saturating_duration_since(self.since) >= SWITCH_HOLD_MAX => {
                Settled::TimedOut
            }
            Some(_) => Settled::Holding,
        }
    }

    pub fn held_for(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.since)
    }

    pub fn with_ticket(self, ticket: u64) -> Self {
        Self { ticket, ..self }
    }

    pub fn mark(&self) -> u64 {
        self.mark
    }

    pub fn ticket(&self) -> u64 {
        self.ticket
    }

    pub fn released(&self) -> bool {
        self.released
    }

    pub fn release(&mut self) -> bool {
        !std::mem::replace(&mut self.released, true)
    }

    pub fn due_for_release(&self, now: Instant) -> bool {
        !self.released && self.held_for(now) >= SWITCH_ACTIVATE_AFTER
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(id: &str) -> TabId {
        TabId::new(id)
    }

    fn cold(mark: u64) -> Option<PageFrame> {
        Some(PageFrame {
            mark,
            widget_hidden: true,
        })
    }

    fn drawn(mark: u64) -> Option<PageFrame> {
        Some(PageFrame {
            mark,
            widget_hidden: false,
        })
    }

    #[test]
    fn a_switch_to_a_cold_page_holds_the_outgoing_page() {
        let now = Instant::now();
        let hold = begin(&[tab("a")], &[tab("b")], true, cold(7), now).expect("held");
        assert_eq!(hold.outgoing, tab("a"));
        assert_eq!(hold.incoming, tab("b"));
    }

    #[test]
    fn only_a_single_cold_page_replacing_a_shown_page_is_held() {
        let now = Instant::now();
        assert_eq!(begin(&[tab("a")], &[tab("b")], true, drawn(7), now), None);
        assert_eq!(begin(&[tab("a")], &[tab("b")], false, cold(7), now), None);
        assert_eq!(begin(&[tab("a")], &[tab("b")], true, None, now), None);
        assert_eq!(begin(&[tab("a")], &[tab("a")], true, cold(7), now), None);
        assert_eq!(begin(&[], &[tab("b")], true, cold(7), now), None);
        assert_eq!(
            begin(&[tab("a")], &[tab("b"), tab("c")], true, cold(7), now),
            None
        );
    }

    #[test]
    fn the_hold_ends_on_the_first_new_frame_or_at_its_limit() {
        let now = Instant::now();
        let hold = begin(&[tab("a")], &[tab("b")], true, cold(7), now).expect("held");
        assert_eq!(hold.settle(cold(7), now), Settled::Holding);
        assert_eq!(hold.settle(drawn(7), now), Settled::Holding);
        assert_eq!(hold.settle(cold(8), now), Settled::Holding);
        assert_eq!(hold.settle(drawn(8), now), Settled::Drawn);
        assert_eq!(hold.settle(None, now), Settled::Gone);
        assert_eq!(
            hold.settle(drawn(7), now + SWITCH_HOLD_MAX),
            Settled::TimedOut
        );
    }

    #[test]
    fn held_slots_never_collide_with_real_tabs() {
        let slot = held_slot(&tab("tab-1"));
        assert_ne!(slot, tab("tab-1"));
        assert_eq!(slot.as_str().strip_suffix(HELD_SUFFIX), Some("tab-1"));
    }
}
