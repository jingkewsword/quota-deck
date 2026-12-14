use std::time::{Duration, Instant};

// The widget normally acknowledges after the tab has left the viewport.
// Never let a lost webview event strand the widget in the hidden state.
#[derive(Default)]
pub(super) struct Reveal {
    serial: u32,
    pending: Option<(Instant, u64)>,
}

impl Reveal {
    pub(super) fn start(&mut self, now: Instant, hold_ms: u64) -> Option<u32> {
        if let Some((_, hold)) = &mut self.pending {
            *hold = (*hold).max(hold_ms);
            return None;
        }
        self.serial = self.serial.wrapping_add(1);
        self.pending = Some((now + Duration::from_millis(500), hold_ms));
        Some(self.serial)
    }

    pub(super) fn acknowledged(&self, serial: u32) -> Option<u64> {
        self.pending
            .filter(|_| serial == self.serial)
            .map(|(_, hold)| hold)
    }

    pub(super) fn deadline(&self) -> Option<(Instant, u64)> {
        self.pending
    }

    pub(super) fn serial(&self) -> Option<u32> {
        self.pending.map(|_| self.serial)
    }

    pub(super) fn cancel(&mut self) {
        self.pending = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_and_focus_extend_hover_hold_without_restarting_or_extending_deadline() {
        let mut state = Reveal::default();
        let t = Instant::now();
        let id = state.start(t, 0).unwrap();
        assert_eq!(state.start(t + Duration::from_millis(60), 1500), None);
        assert_eq!(state.start(t + Duration::from_millis(80), 600), None);
        assert_eq!(state.acknowledged(id), Some(1500));
        assert_eq!(
            state.deadline(),
            Some((t + Duration::from_millis(500), 1500))
        );
    }

    #[test]
    fn cancelled_or_late_frames_cannot_open_another_dock() {
        let mut state = Reveal::default();
        let id = state.start(Instant::now(), 600).unwrap();
        state.cancel();
        assert_eq!(state.acknowledged(id), None);
        assert_eq!(state.deadline(), None);
        let next = state.start(Instant::now(), 0).unwrap();
        assert_eq!(state.acknowledged(id), None);
        assert_eq!(state.acknowledged(next), Some(0));
    }
}
