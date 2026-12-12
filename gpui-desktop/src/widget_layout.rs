//! Logical pixels used by both the GPUI flex layout and the resize request.
pub const FRAME_INSET: f32 = 10.;
pub const BORDER: f32 = 2.;
pub const FOOTER_GAP: f32 = 6.;
pub const CARD_INSET: f32 = 7.;
pub const MIN_HEIGHT: f32 = 140.;

pub fn height(cards: f32, footer: f32, locked: bool, work_area: f32) -> f32 {
    // Round up separately. A fractional DPI can round the scroll viewport
    // down even when the measured content rounds up.
    let edge = FRAME_INSET + if locked { 0. } else { BORDER };
    let padding = 2. * (edge + CARD_INSET) + FOOTER_GAP;
    let ideal = cards.ceil() + footer.ceil() + padding + 2.;
    ideal.max(MIN_HEIGHT).min((work_area * 0.75).floor())
}

#[derive(Clone, Copy, Default)]
pub struct Fit {
    target: Option<f32>,
    correction: Option<(f32, f32)>,
}

impl Fit {
    /// Only fit a changed layout. A user's vertical resize must survive
    /// refreshes, mouse movement, and footer fade-in.
    pub fn resize(&mut self, desired: f32, actual: f32, force: bool, limit: f32) -> Option<f32> {
        if force || self.target != Some(desired) {
            self.target = Some(desired);
            self.correction = None;
            if (actual - desired).abs() < 1. { return None; }
            self.correction = Some((actual, desired));
            return Some(desired);
        }

        // Win32 applies resize asynchronously. Only compensate a shortfall
        // after the client height changes, and never retry a second time.
        let (before, requested) = self.correction?;
        if (actual - before).abs() < 0.5 { return None; }
        self.correction = None;
        let shortfall = requested - actual;
        if shortfall <= 1. || shortfall > 32. || requested >= limit { return None; }
        Some((requested + shortfall.ceil()).min(limit))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_the_last_row_and_wrapped_footer_at_fractional_dpi() {
        for locked in [true, false] {
            for footer in [26.4, 45.6] {
                let cards = 386.4;
                let h = height(cards, footer, locked, 900.);
                let available = h - 2. * (FRAME_INSET + CARD_INSET)
                    - if locked { 0. } else { 2. * BORDER } - FOOTER_GAP - footer;
                assert!(available >= cards + 2.);
            }
        }
        assert_eq!(height(46., 26., false, 900.), MIN_HEIGHT);
        assert_eq!(height(1200., 26., false, 821.), 615.);
    }

    #[test]
    fn fits_on_change_without_a_resize_loop_or_overriding_a_manual_height() {
        let mut fit = Fit::default();
        assert_eq!(fit.resize(480., 440., false, 720.), Some(480.));
        assert_eq!(fit.resize(480., 440., false, 720.), None);
        assert_eq!(fit.resize(480., 468., false, 720.), Some(492.));
        assert_eq!(fit.resize(480., 480., false, 720.), None);
        assert_eq!(fit.resize(480., 456., false, 720.), None);
        assert_eq!(fit.resize(720., 456., false, 720.), Some(720.));
        assert_eq!(fit.resize(720., 710., false, 720.), None);
        assert_eq!(fit.resize(140., 710., false, 720.), Some(140.));
    }
}
