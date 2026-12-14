use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct Hover {
    armed: bool,
    since: Option<Instant>,
}

impl Hover {
    // Do not immediately reopen if the release point lies on the folded tab.
    pub(crate) fn folded(armed: bool) -> Self {
        Self { armed, since: None }
    }

    pub(crate) fn pause(&mut self) {
        self.since = None;
    }

    pub(crate) fn due(&mut self, folded: bool, over: bool, now: Instant) -> bool {
        if !over {
            self.armed = true;
        }
        if over != folded || (folded && !self.armed) {
            self.pause();
            return false;
        }
        let delay = Duration::from_millis(if folded { 150 } else { 550 });
        now.duration_since(*self.since.get_or_insert(now)) >= delay
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_after_interaction_or_missing_sample_requires_a_fresh_exit_delay() {
        let mut hover = Hover::folded(true);
        let t = Instant::now();
        let at = |n| t + Duration::from_millis(n);
        assert!(!hover.due(true, true, t));
        assert!(hover.due(true, true, at(150)));
        let mut open = Hover::default();
        assert!(!open.due(false, false, at(200)));
        open.pause();
        assert!(!open.due(false, false, at(3000)));
        assert!(!open.due(false, false, at(3549)));
        assert!(open.due(false, false, at(3550)));
    }

    #[test]
    fn release_on_tab_requires_leaving_before_hover_and_cancels_transient_exit() {
        let mut hover = Hover::default();
        let t = Instant::now();
        let at = |n| t + Duration::from_millis(n);
        assert!(!hover.due(true, true, t));
        assert!(!hover.due(true, true, at(300)));
        assert!(!hover.due(true, false, at(310)));
        assert!(!hover.due(true, true, at(320)));
        assert!(hover.due(true, true, at(470)));
        let mut open = Hover::default();
        assert!(!open.due(false, false, at(480)));
        assert!(!open.due(false, true, at(600)));
        assert!(!open.due(false, false, at(900)));
        assert!(open.due(false, false, at(1450)));
    }
}
