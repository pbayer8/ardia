use std::time::Instant;

use gpui::{MouseButton, Pixels, Point};

use crate::linux::{DOUBLE_CLICK_INTERVAL, is_within_click_distance};

pub(crate) struct ClickCount {
    last_mouse_button: Option<MouseButton>,
    last_click: Instant,
    last_location: Point<Pixels>,
    current_count: usize,
}

impl ClickCount {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            last_mouse_button: None,
            last_click: now,
            last_location: Point::default(),
            current_count: 0,
        }
    }

    pub(crate) fn press(
        &mut self,
        button: MouseButton,
        location: Point<Pixels>,
        now: Instant,
    ) -> usize {
        let continues = now.saturating_duration_since(self.last_click) < DOUBLE_CLICK_INTERVAL
            && self.last_mouse_button == Some(button)
            && is_within_click_distance(self.last_location, location);
        self.current_count = if continues { self.current_count + 1 } else { 1 };
        self.last_click = now;
        self.last_mouse_button = Some(button);
        self.last_location = location;
        self.current_count
    }

    pub(crate) fn current(&self) -> usize {
        self.current_count
    }

    pub(crate) fn interrupt(&mut self) {
        self.last_mouse_button = None;
        self.current_count = 0;
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui::{MouseButton, point, px};

    use super::ClickCount;

    #[test]
    fn an_interrupted_sequence_starts_over_at_one() {
        let start = std::time::Instant::now();
        let at = point(px(40.0), px(10.0));
        let soon = start + Duration::from_millis(100);
        let mut clicks = ClickCount::new(start);
        assert_eq!(clicks.press(MouseButton::Left, at, start), 1);
        assert_eq!(clicks.press(MouseButton::Left, at, soon), 2);
        assert_eq!(clicks.current(), 2);
        let mut clicks = ClickCount::new(start);
        assert_eq!(clicks.press(MouseButton::Left, at, start), 1);
        clicks.interrupt();
        assert_eq!(clicks.current(), 0);
        assert_eq!(clicks.press(MouseButton::Left, at, soon), 1);
    }
}
