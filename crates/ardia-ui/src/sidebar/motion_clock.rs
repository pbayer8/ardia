use std::cell::Cell;
use std::time::{Duration, Instant};

thread_local! {
    static STEPPED: Cell<Option<(Instant, Duration)>> = const { Cell::new(None) };
    static STEPPED_FROM_MS: Cell<i64> = const { Cell::new(0) };
    static STILL: Cell<bool> = const { Cell::new(false) };
}

pub fn note_still(still: bool) {
    STILL.with(|cell| cell.set(still));
}

pub fn still() -> bool {
    STILL.with(Cell::get)
}

pub fn now() -> Instant {
    STEPPED.with(|stepped| {
        stepped
            .get()
            .map_or_else(Instant::now, |(base, ahead)| base + ahead)
    })
}

pub fn now_ms() -> i64 {
    STEPPED.with(|stepped| {
        stepped
            .get()
            .map_or_else(ardia_state::store::now_ms, |(_, ahead)| {
                STEPPED_FROM_MS.with(Cell::get) + ahead.as_millis() as i64
            })
    })
}

pub fn since(at: Instant) -> Duration {
    now().saturating_duration_since(at)
}

pub fn step_by_hand() {
    STEPPED_FROM_MS.with(|from| from.set(ardia_state::store::now_ms()));
    STEPPED.with(|stepped| stepped.set(Some((Instant::now(), Duration::ZERO))));
}

pub fn advance(by: Duration) {
    STEPPED.with(|stepped| {
        if let Some((base, ahead)) = stepped.get() {
            stepped.set(Some((base, ahead + by)));
        }
    });
}

pub fn run_freely() {
    STEPPED.with(|stepped| stepped.set(None));
}

pub fn stepped() -> bool {
    STEPPED.with(|stepped| stepped.get().is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stepped_clock_moves_only_when_advanced() {
        step_by_hand();
        let start = now();
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(now(), start);
        advance(Duration::from_millis(16));
        assert_eq!(since(start), Duration::from_millis(16));
        run_freely();
        assert!(!stepped());
    }

    fn production_code(text: &str) -> String {
        let mut kept = String::new();
        let mut lines = text.lines();
        while let Some(line) = lines.next() {
            if line.trim() != "#[cfg(test)]" {
                kept.push_str(line);
                kept.push('\n');
                continue;
            }
            let Some(item) = lines.next() else { break };
            if item.trim_end().ends_with(';') {
                continue;
            }
            for inner in lines.by_ref() {
                if inner == "}" {
                    break;
                }
            }
        }
        kept
    }

    #[test]
    fn the_guard_reads_production_code_after_a_test_only_helper() {
        let text = "fn a() {}\n#[cfg(test)]\nuse std::x;\n#[cfg(test)]\nfn helper() {\n    Instant::now();\n}\n\nfn motion() {\n    wall();\n}\n#[cfg(test)]\nmod tests {\n    fn t() {}\n}\n";
        let kept = production_code(text);
        assert!(kept.contains("fn motion()"));
        assert!(kept.contains("wall();"));
        assert!(!kept.contains("helper"));
        assert!(!kept.contains("Instant::now()"));
        assert!(!kept.contains("mod tests"));
    }

    #[test]
    fn sidebar_motion_reads_the_motion_clock_so_tests_can_step_it() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for file in [
            "sidebar/drag.rs",
            "sidebar/drag_motion.rs",
            "sidebar/list_motion.rs",
            "sidebar/pager.rs",
            "swipe_pager.rs",
            "onboarding/mod.rs",
            "onboarding/overlay_motion.rs",
            "onboarding/section_pager.rs",
            "sidebar/group_list/motion.rs",
            "content/pane_drag.rs",
            "window/hover_hold.rs",
            "sidebar/footer.rs",
            "window/sidebar_peek.rs",
            "window/parts.rs",
            "sidebar/row_look.rs",
            "sidebar/selected_pill.rs",
            "primitives/hover_fill.rs",
            "sidebar/scroll_hold.rs",
            "sidebar/dock_drag.rs",
            "sidebar/strip_motion.rs",
            "window/backdrop.rs",
            "window/swipe_overlay.rs",
            "window/page_overlays.rs",
            "popovers/downloads.rs",
            "onboarding/anon.rs",
            "media/sidebar_player.rs",
            "content/auto_hide.rs",
        ] {
            let text = std::fs::read_to_string(src.join(file)).expect("the motion source");
            let product = production_code(&text);
            assert!(
                !product.contains("Instant::now"),
                "{file} reads the wall clock; use motion_clock::now() so a film that steps the clock sees the same time"
            );
            assert!(
                !product.contains(".elapsed()"),
                "{file} reads wall-clock elapsed(); use motion_clock::since(...) so stepped-clock tests advance it deterministically"
            );
        }
    }
}
