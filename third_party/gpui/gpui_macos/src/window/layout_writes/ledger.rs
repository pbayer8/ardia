use super::crash_note;
use std::collections::HashMap;

pub(super) const BURST_AFTER: u32 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Writer {
    TrafficLights,
    LiquidGlass,
    VisualEffect,
    PageView,
}

impl Writer {
    pub const ALL: [Writer; 4] = [
        Writer::TrafficLights,
        Writer::LiquidGlass,
        Writer::VisualEffect,
        Writer::PageView,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Writer::TrafficLights => "traffic",
            Writer::LiquidGlass => "glass",
            Writer::VisualEffect => "effect",
            Writer::PageView => "page",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Writes {
    pub(super) traffic: u32,
    pub(super) glass: u32,
    pub(super) effect: u32,
    pub(super) page: u32,
}

impl Writes {
    fn count_mut(&mut self, writer: Writer) -> &mut u32 {
        match writer {
            Writer::TrafficLights => &mut self.traffic,
            Writer::LiquidGlass => &mut self.glass,
            Writer::VisualEffect => &mut self.effect,
            Writer::PageView => &mut self.page,
        }
    }

    pub(super) fn busiest(&self) -> u32 {
        self.traffic.max(self.glass).max(self.effect).max(self.page)
    }

    pub(super) fn line(&self) -> String {
        format!(
            "ardia-layout-writes traffic={} glass={} effect={} page={}",
            self.traffic, self.glass, self.effect, self.page
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Quiet,
    Burst { writes: Writes, first: bool },
}

#[derive(Default)]
struct Tally {
    writes: Writes,
    reported: bool,
}

#[derive(Default)]
pub(super) struct Ledger {
    turn: u64,
    windows: HashMap<usize, Tally>,
}

impl Ledger {
    pub(super) fn note(
        &mut self,
        turn: u64,
        window: usize,
        writer: Writer,
        on_first_burst: Option<fn(Writer)>,
    ) {
        if let Outcome::Burst { writes, first } = self.record(turn, window, writer) {
            crash_note::publish(&writes.line());
            if let Some(on_first_burst) = on_first_burst.filter(|_| first) {
                on_first_burst(writer);
            }
        }
    }

    fn record(&mut self, turn: u64, window: usize, writer: Writer) -> Outcome {
        if self.turn != turn {
            self.turn = turn;
            self.windows.clear();
        }
        let tally = self.windows.entry(window).or_default();
        let count = tally.writes.count_mut(writer);
        *count = count.saturating_add(1);
        if tally.writes.busiest() <= BURST_AFTER {
            return Outcome::Quiet;
        }
        let first = !tally.reported;
        tally.reported = true;
        Outcome::Burst {
            writes: tally.writes,
            first,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static BURSTS_SEEN: AtomicU32 = AtomicU32::new(0);
    static LAST_BURST_BY: AtomicU32 = AtomicU32::new(u32::MAX);

    fn count_burst(writer: Writer) {
        BURSTS_SEEN.fetch_add(1, Ordering::SeqCst);
        LAST_BURST_BY.store(writer as u32, Ordering::SeqCst);
    }

    fn note_many(ledger: &mut Ledger, turn: u64, window: usize, writer: Writer, times: u32) {
        for _ in 0..times {
            ledger.note(turn, window, writer, Some(count_burst));
        }
    }

    fn write_many(ledger: &mut Ledger, turn: u64, window: usize, writer: Writer, times: u32) {
        for _ in 0..times {
            ledger.record(turn, window, writer);
        }
    }

    #[test]
    fn writes_up_to_the_limit_in_one_turn_are_quiet() {
        let mut ledger = Ledger::default();
        for _ in 0..BURST_AFTER {
            assert_eq!(ledger.record(1, 7, Writer::LiquidGlass), Outcome::Quiet);
        }
    }

    #[test]
    fn the_write_past_the_limit_is_the_first_burst_and_later_ones_are_not() {
        let mut ledger = Ledger::default();
        write_many(&mut ledger, 1, 7, Writer::LiquidGlass, BURST_AFTER);
        assert_eq!(
            ledger.record(1, 7, Writer::LiquidGlass),
            Outcome::Burst {
                writes: Writes {
                    glass: BURST_AFTER + 1,
                    ..Writes::default()
                },
                first: true
            }
        );
        assert_eq!(
            ledger.record(1, 7, Writer::LiquidGlass),
            Outcome::Burst {
                writes: Writes {
                    glass: BURST_AFTER + 2,
                    ..Writes::default()
                },
                first: false
            }
        );
    }

    #[test]
    fn a_burst_line_carries_every_subsystem_of_that_window() {
        let mut ledger = Ledger::default();
        write_many(&mut ledger, 1, 7, Writer::TrafficLights, 3);
        write_many(&mut ledger, 1, 7, Writer::VisualEffect, 2);
        write_many(&mut ledger, 1, 7, Writer::PageView, 1);
        write_many(&mut ledger, 1, 7, Writer::LiquidGlass, BURST_AFTER);
        let Outcome::Burst { writes, .. } = ledger.record(1, 7, Writer::LiquidGlass) else {
            panic!("the glass writes passed the limit");
        };
        assert_eq!(
            writes.line(),
            format!(
                "ardia-layout-writes traffic=3 glass={} effect=2 page=1",
                BURST_AFTER + 1
            )
        );
    }

    #[test]
    fn each_subsystem_is_counted_on_its_own() {
        for writer in [
            Writer::TrafficLights,
            Writer::VisualEffect,
            Writer::PageView,
        ] {
            let mut ledger = Ledger::default();
            write_many(&mut ledger, 1, 7, writer, BURST_AFTER);
            assert!(matches!(
                ledger.record(1, 7, writer),
                Outcome::Burst { first: true, .. }
            ));
        }
        let mut ledger = Ledger::default();
        write_many(&mut ledger, 1, 7, Writer::TrafficLights, BURST_AFTER);
        write_many(&mut ledger, 1, 7, Writer::LiquidGlass, BURST_AFTER);
        assert_eq!(
            ledger.record(1, 7, Writer::PageView),
            Outcome::Quiet,
            "subsystems under the limit don't add up to a burst"
        );
    }

    #[test]
    fn windows_are_counted_apart() {
        let mut ledger = Ledger::default();
        write_many(&mut ledger, 1, 7, Writer::LiquidGlass, BURST_AFTER);
        write_many(&mut ledger, 1, 8, Writer::LiquidGlass, BURST_AFTER);
        assert!(matches!(
            ledger.record(1, 7, Writer::LiquidGlass),
            Outcome::Burst { first: true, .. }
        ));
        assert!(matches!(
            ledger.record(1, 8, Writer::LiquidGlass),
            Outcome::Burst { first: true, .. }
        ));
    }

    #[test]
    fn a_new_turn_starts_every_count_again() {
        let mut ledger = Ledger::default();
        write_many(&mut ledger, 1, 7, Writer::LiquidGlass, BURST_AFTER + 5);
        assert_eq!(ledger.record(2, 7, Writer::LiquidGlass), Outcome::Quiet);
        write_many(&mut ledger, 2, 7, Writer::LiquidGlass, BURST_AFTER - 1);
        assert_eq!(
            ledger.record(2, 7, Writer::LiquidGlass),
            Outcome::Burst {
                writes: Writes {
                    glass: BURST_AFTER + 1,
                    ..Writes::default()
                },
                first: true
            }
        );
    }

    #[test]
    fn a_burst_publishes_the_crash_note_and_counts_once_per_window_and_turn() {
        let _guard = crash_note::ONE_AT_A_TIME
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crash_note::clear();
        BURSTS_SEEN.store(0, Ordering::SeqCst);
        let mut ledger = Ledger::default();

        note_many(&mut ledger, 1, 7, Writer::TrafficLights, 2);
        note_many(&mut ledger, 1, 7, Writer::PageView, 1);
        note_many(&mut ledger, 1, 7, Writer::LiquidGlass, BURST_AFTER);
        assert_eq!(crash_note::published(), None);
        assert_eq!(BURSTS_SEEN.load(Ordering::SeqCst), 0);

        note_many(&mut ledger, 1, 7, Writer::LiquidGlass, 1);
        assert_eq!(
            crash_note::published(),
            Some(format!(
                "ardia-layout-writes traffic=2 glass={} effect=0 page=1",
                BURST_AFTER + 1
            ))
        );
        assert_eq!(BURSTS_SEEN.load(Ordering::SeqCst), 1);
        assert_eq!(
            LAST_BURST_BY.load(Ordering::SeqCst),
            Writer::LiquidGlass as u32,
            "the observer is told which subsystem passed the limit"
        );

        note_many(&mut ledger, 1, 7, Writer::LiquidGlass, 30);
        assert_eq!(
            crash_note::published(),
            Some(format!(
                "ardia-layout-writes traffic=2 glass={} effect=0 page=1",
                BURST_AFTER + 31
            ))
        );
        assert_eq!(BURSTS_SEEN.load(Ordering::SeqCst), 1);

        note_many(&mut ledger, 1, 8, Writer::VisualEffect, BURST_AFTER + 1);
        assert_eq!(
            LAST_BURST_BY.load(Ordering::SeqCst),
            Writer::VisualEffect as u32
        );
        assert_eq!(
            crash_note::published(),
            Some(format!(
                "ardia-layout-writes traffic=0 glass=0 effect={} page=0",
                BURST_AFTER + 1
            ))
        );
        assert_eq!(BURSTS_SEEN.load(Ordering::SeqCst), 2);

        note_many(&mut ledger, 2, 7, Writer::LiquidGlass, BURST_AFTER + 1);
        assert_eq!(BURSTS_SEEN.load(Ordering::SeqCst), 3);
        crash_note::clear();
    }

    #[test]
    fn every_writer_has_its_own_crash_note_key() {
        let keys: Vec<&str> = Writer::ALL.iter().map(|writer| writer.name()).collect();
        assert_eq!(keys, ["traffic", "glass", "effect", "page"]);
        let mut all = Writes::default();
        for writer in Writer::ALL {
            *all.count_mut(writer) += 1;
        }
        let line = all.line();
        for key in keys {
            assert!(line.contains(&format!(" {key}=1")), "{line}");
        }
    }

    #[test]
    fn a_burst_without_an_observer_still_publishes_the_crash_note() {
        let _guard = crash_note::ONE_AT_A_TIME
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crash_note::clear();
        let mut ledger = Ledger::default();
        for _ in 0..=BURST_AFTER {
            ledger.note(1, 7, Writer::PageView, None);
        }
        assert_eq!(
            crash_note::published(),
            Some(format!(
                "ardia-layout-writes traffic=0 glass=0 effect=0 page={}",
                BURST_AFTER + 1
            ))
        );
        crash_note::clear();
    }
}
