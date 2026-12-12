pub use quota_deck_forecast::balance::{BalanceForecast, balance_forecast};
#[cfg(windows)]
use quota_deck_forecast::balance::balance_depletion_time;

const HOUR: u64 = 3_600_000;

/// Select non-overlapping measured labels, reserving today's label first.
pub fn select_day_labels(candidates: &[(bool, f32, f32)]) -> Vec<usize> {
    let mut order: Vec<_> = (0..candidates.len()).collect();
    order.sort_by_key(|&i| !candidates[i].0);
    let mut selected = Vec::new();
    for i in order {
        let (_, start, width) = candidates[i];
        if selected.iter().any(|&j| {
            let (_, other, other_width) = candidates[j];
            start < other + other_width + 2. && other < start + width + 2.
        }) { continue; }
        selected.push(i);
    }
    selected
}

/// Fraction from the top of the plot, including the canvas padding.
pub fn plot_y(value: f32, logarithmic_max: Option<f64>) -> f32 {
    let scaled = logarithmic_max.map_or(value, |max| {
        ((f64::from(value) * max).max(0.).ln_1p() / max.ln_1p()) as f32
    });
    0.94 - 0.88 * scaled
}

/// The dashed reference stops where the future budget starts.
#[derive(Clone, Copy)]
pub struct MeanEcho {
    pub end: f32,
    pub value: f32,
}

impl MeanEcho {
    pub fn new(value: Option<f32>, projected: &[(f32, f32)]) -> Option<Self> {
        let value = value?;
        let end = projected.first()?.0;
        (end > 0.).then_some(Self { end, value })
    }

    pub fn hit(self, x: f32, y: f32, height: f32, log_max: Option<f64>) -> bool {
        (0.0..self.end).contains(&x) && (y - height * plot_y(self.value, log_max)).abs() <= 5.
    }
}

/// Do not select a point across a sampling gap; tolerance covers a single pixel edge.
pub fn nearest_in_runs(runs: &[Vec<(f32, f32)>], x: f32, tolerance: f32) -> Option<(f32, f32)> {
    runs.iter().filter(|run| {
        run.first().zip(run.last()).is_some_and(|(first, last)|
            x >= first.0 - tolerance && x <= last.0 + tolerance)
    }).flat_map(|run| run.iter().copied()).min_by(|a, b|
        (a.0 - x).abs().total_cmp(&(b.0 - x).abs()))
}

pub use quota_model::calendar::{DaySegment, day_segments_with};

#[cfg(windows)]
fn local_time(epoch_ms: u64) -> Option<windows_sys::Win32::Foundation::SYSTEMTIME> {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn FileTimeToSystemTime(file: *const FILETIME, utc: *mut SYSTEMTIME) -> i32;
        fn SystemTimeToTzSpecificLocalTimeEx(
            zone: *const std::ffi::c_void,
            utc: *const SYSTEMTIME,
            local: *mut SYSTEMTIME,
        ) -> i32;
    }
    let ticks = epoch_ms.checked_mul(10_000)?.checked_add(116_444_736_000_000_000)?;
    let file = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let mut utc = std::mem::MaybeUninit::<SYSTEMTIME>::uninit();
    let mut local = std::mem::MaybeUninit::<SYSTEMTIME>::uninit();
    // The APIs initialize their output on success; null uses the active zone.
    unsafe {
        if FileTimeToSystemTime(&file, utc.as_mut_ptr()) == 0
            || SystemTimeToTzSpecificLocalTimeEx(std::ptr::null(), utc.as_ptr(), local.as_mut_ptr()) == 0
        {
            return None;
        }
        Some(local.assume_init())
    }
}

#[cfg(windows)]
pub fn local_reset_label(reset_at: u64) -> Option<String> {
    let t = local_time(reset_at)?;
    Some(format!("{:02}-{:02} {:02}:{:02}", t.wMonth, t.wDay, t.wHour, t.wMinute))
}

#[cfg(windows)]
pub fn local_date_label(at: u64) -> Option<String> {
    let t = local_time(at)?;
    Some(format!("{:04}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay))
}

#[cfg(windows)]
pub fn day_segments(reset_at: u64, period_ms: u64, now: u64) -> Vec<DaySegment> {
    day_segments_with(reset_at, period_ms, now, |ts| {
        let t = local_time(ts)?;
        Some((t.wYear, t.wMonth, t.wDay))
    }).unwrap_or_default()
}

#[cfg(windows)]
pub fn hour_segments(reset_at: u64, period_ms: u64, now: u64) -> Vec<DaySegment> {
    let Some(start) = reset_at.checked_sub(period_ms) else { return Vec::new() };
    if period_ms == 0 || period_ms > 5 * HOUR { return Vec::new(); }
    let mut cursor = start;
    let mut result = Vec::new();
    while cursor < reset_at && result.len() < 8 {
        let Some(local) = local_time(cursor) else { return Vec::new() };
        let key = (local.wYear, local.wMonth, local.wDay, local.wHour);
        let mut lo = cursor;
        let mut hi = cursor.saturating_add(HOUR).min(reset_at);
        if hi < reset_at && local_time(hi).is_some_and(|t| (t.wYear, t.wMonth, t.wDay, t.wHour) == key) {
            hi = hi.saturating_add(HOUR).min(reset_at);
        }
        if hi < reset_at || local_time(hi.saturating_sub(1)).is_some_and(|t|
            (t.wYear, t.wMonth, t.wDay, t.wHour) != key) {
            while hi - lo > 1 {
                let mid = lo + (hi - lo) / 2;
                if local_time(mid).is_some_and(|t| (t.wYear, t.wMonth, t.wDay, t.wHour) == key) { lo = mid; }
                else { hi = mid; }
            }
        }
        result.push(DaySegment {
            label: format!("{:02}:{:02}", local.wHour, local.wMinute),
            start: ((cursor - start) as f64 / period_ms as f64) as f32,
            end: ((hi - start) as f64 / period_ms as f64) as f32,
            today: cursor <= now && now < hi,
            start_ms: cursor,
            end_ms: hi,
        });
        if hi <= cursor { return Vec::new(); }
        cursor = hi;
    }
    if cursor == reset_at { result } else { Vec::new() }
}

/// Only the hover label distinguishes a short weekly estimate.
#[cfg(windows)]
pub fn balance_forecast_label(forecast: BalanceForecast, start: u64, end: u64) -> Option<String> {
    if let Some(at) = balance_depletion_time(forecast, start, end) {
        let prefix = if forecast.preliminary { "初估" } else { "预计" };
        Some(format!("{prefix} {} 耗尽", local_reset_label(at)?))
    } else if forecast.preliminary {
        Some(format!("初估重置时剩余 {:.1}%", f64::from(forecast.to.1) * 100.))
    } else {
        Some(format!("重置时预计剩余 {:.2}%", f64::from(forecast.to.1) * 100.))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mean_echo_tracks_the_drawn_line_only_in_history() {
        let projection = [(0.8, 0.1), (1., 0.2)];
        let echo = MeanEcho::new(Some(0.05), &projection).unwrap();
        assert!(echo.hit(0.3, 90., 100., None));
        assert!(!echo.hit(0.3, 75., 100., None));
        assert!(echo.hit(0.3, 74., 100., Some(20.)));
        assert!(!echo.hit(0.3, 90., 100., Some(20.)));
        assert!(!echo.hit(0.8, 90., 100., None));
        assert!(!echo.hit(0.9, 90., 100., None));
        assert!(MeanEcho::new(None, &projection).is_none());
        assert!(MeanEcho::new(Some(0.05), &[]).is_none());
    }

    #[test]
    fn day_labels_do_not_overlap_and_today_has_priority() {
        let labels = [(false, 0., 30.), (true, 20., 30.), (false, 70., 30.)];
        assert_eq!(select_day_labels(&labels), vec![1, 2]);
    }

    #[test]
    fn first_last_and_dst_day_have_proportional_widths() {
        let dates = |t| Some((2026, 3, if t < 24 * HOUR { 7 } else if t < 47 * HOUR { 8 } else { 9 }));
        let seg = day_segments_with(55 * HOUR, 43 * HOUR, 35 * HOUR, dates).unwrap();
        assert_eq!(seg.len(), 3);
        assert_eq!(seg[0].label, "03-07");
        assert_eq!(seg[0].start, 0.);
        assert_eq!(seg[0].end, 12.0 / 43.0);
        assert_eq!(seg[1].end, 35.0 / 43.0);
        assert!(seg[1].today && !seg[0].today && !seg[2].today);
        assert_eq!(seg[2].end, 1.0);
    }

    #[cfg(windows)]
    #[test]
    fn short_estimate_is_labeled_only_on_hover() {
        let line = BalanceForecast {
            from: (0., 0.7), to: (1., 0.62), depleted: false, preliminary: true, lookback_ms: 12 * HOUR, rate_per_hour: 2.,
        };
        assert_eq!(balance_forecast_label(line, 0, 24 * HOUR).unwrap(), "初估重置时剩余 62.0%");
    }

    #[test]
    fn weekly_fixture_projects_and_insufficient_short_history_does_not() {
        let now = 1_800_000_000_000;
        let snapshot = crate::model::demo(now);
        let meters: Vec<_> = crate::model::meters(&snapshot["providers"]["codex"]["data"]).collect();
        let weekly = balance_forecast(&snapshot, &meters[1], now, 5).unwrap();
        assert!((weekly.from.1 - 0.44).abs() < 1e-6 && weekly.to.1 < weekly.from.1);
        assert!(balance_forecast(&snapshot, &meters[0], now, 5).is_none());
    }
}
