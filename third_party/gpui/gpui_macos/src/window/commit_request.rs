use std::time::{Duration, Instant};

#[derive(Debug, Default)]
pub(super) struct CommitRequest {
    requested: bool,
    observing: bool,
    yield_until: Option<Instant>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BeforeWaiting {
    Idle,
    Commit,
    YieldFor(Duration),
}

impl CommitRequest {
    #[cfg(test)]
    pub(super) fn requested(&self) -> bool {
        self.requested
    }

    pub(super) fn request(&mut self) -> bool {
        self.requested = true;
        !std::mem::replace(&mut self.observing, true)
    }

    pub(super) fn yield_until(&mut self, until: Instant) {
        if self.requested {
            self.yield_until = Some(until);
        }
    }

    pub(super) fn take(&mut self) -> bool {
        let requested = std::mem::take(&mut self.requested);
        if requested {
            self.observing = false;
            self.yield_until = None;
        }
        requested
    }

    pub(super) fn before_waiting(&mut self, closed: bool, now: Instant) -> BeforeWaiting {
        if closed || !self.requested {
            self.observing = false;
            self.yield_until = None;
            return BeforeWaiting::Idle;
        }
        match self.yield_until {
            Some(until) if until > now => BeforeWaiting::YieldFor(until - now),
            _ => {
                self.yield_until = None;
                self.observing = false;
                BeforeWaiting::Commit
            }
        }
    }

    pub(super) fn observer_failed(&mut self, closed: bool) -> bool {
        self.observing = false;
        !closed && self.requested
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const YIELD: Duration = Duration::from_millis(7);

    #[test]
    fn a_wake_without_a_pending_draw_leaves_no_deadline_for_a_later_draw() {
        let now = Instant::now();
        let mut commit = CommitRequest::default();
        commit.yield_until(now + YIELD);
        assert!(
            commit.request(),
            "the later draw schedules its own observer"
        );
        assert_eq!(commit.before_waiting(false, now), BeforeWaiting::Commit);
    }

    #[test]
    fn a_wake_paired_with_its_draw_yields_before_committing() {
        let now = Instant::now();
        let mut commit = CommitRequest::default();
        assert!(commit.request());
        commit.yield_until(now + YIELD);
        assert_eq!(
            commit.before_waiting(false, now),
            BeforeWaiting::YieldFor(YIELD)
        );
        assert!(
            !commit.request(),
            "a draw in the yield joins the pending observer"
        );
        assert_eq!(
            commit.before_waiting(false, now + YIELD),
            BeforeWaiting::Commit
        );
    }

    #[test]
    fn a_draw_after_a_native_frame_took_the_request_gets_its_own_commit() {
        let now = Instant::now();
        let mut commit = CommitRequest::default();
        assert!(commit.request());
        commit.yield_until(now + YIELD);
        assert_eq!(
            commit.before_waiting(false, now),
            BeforeWaiting::YieldFor(YIELD)
        );
        assert!(commit.take(), "a native frame presents the requested draw");
        assert!(
            commit.request(),
            "the next draw schedules an observer instead of waiting on the old yield"
        );
        assert_eq!(commit.before_waiting(false, now), BeforeWaiting::Commit);
    }

    #[test]
    fn a_frame_that_did_not_present_puts_its_request_back() {
        let now = Instant::now();
        let mut commit = CommitRequest::default();
        assert!(commit.request());
        assert!(commit.take());
        assert!(!commit.requested());
        assert!(
            commit.request(),
            "restoring the request schedules a commit again"
        );
        assert_eq!(commit.before_waiting(false, now), BeforeWaiting::Commit);
    }

    #[test]
    fn nothing_commits_once_the_window_closes_or_nothing_was_asked() {
        let now = Instant::now();
        let mut commit = CommitRequest::default();
        assert_eq!(commit.before_waiting(false, now), BeforeWaiting::Idle);
        assert!(commit.request());
        assert_eq!(commit.before_waiting(true, now), BeforeWaiting::Idle);
        assert!(commit.request());
        assert!(!commit.observer_failed(true));
        assert!(commit.observer_failed(false));
    }
}
