use crate::model::Meter;
use serde_json::Value;

const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;
const WEEK: u64 = 7 * DAY;
type Date = (u16, u16, u16);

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

/// Do not select a point across a sampling gap; tolerance covers a single pixel edge.
pub fn nearest_in_runs(runs: &[Vec<(f32, f32)>], x: f32, tolerance: f32) -> Option<(f32, f32)> {
    runs.iter().filter(|run| {
        run.first().zip(run.last()).is_some_and(|(first, last)|
            x >= first.0 - tolerance && x <= last.0 + tolerance)
    }).flat_map(|run| run.iter().copied()).min_by(|a, b|
        (a.0 - x).abs().total_cmp(&(b.0 - x).abs()))
}

pub struct DaySegment {
    pub label: String,
    pub start: f32,
    pub end: f32,
    pub today: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BalanceForecast {
    pub from: (f32, f32),
    pub to: (f32, f32),
    pub depleted: bool,
}

/// Display-only extrapolation of the first observed decline, bounded by the
/// current quota window. No estimate is made from a flat or rising segment.
pub fn balance_start_projection(run: &[(f32, f32)]) -> Option<(f32, f32)> {
    let &(x0, y0) = run.first()?;
    if !(0. ..1.).contains(&y0) || !(0. ..=1.).contains(&x0) { return None; }
    let &(x1, y1) = run.iter().skip(1).find(|&&(x, y)| x > x0 && y < y0)?;
    let decline = (y0 - y1) / (x1 - x0);
    if !decline.is_finite() || decline <= 0. { return None; }
    let projected_x = (x0 - (1. - y0) / decline).max(0.);
    (projected_x < x0).then_some((projected_x, 1.))
}

#[cfg(test)]
mod projection_tests {
    use super::balance_start_projection;

    #[test]
    fn start_projection_is_bounded_and_requires_a_decline() {
        let (x, y) = balance_start_projection(&[(0.5, 0.8), (0.6, 0.7)]).unwrap();
        assert!((x - 0.3).abs() < 0.0001 && (y - 1.).abs() < 0.0001);
        let (x, y) = balance_start_projection(&[(0.1, 0.7), (0.2, 0.6)]).unwrap();
        assert_eq!(x, 0.);
        assert_eq!(y, 1.);
        assert!(balance_start_projection(&[(0.1, 0.7), (0.2, 0.7)]).is_none());
        assert!(balance_start_projection(&[(0.1, 0.7)]).is_none());
    }
}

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
        });
        if hi <= cursor { return Vec::new(); }
        cursor = hi;
    }
    if cursor == reset_at { result } else { Vec::new() }
}

fn day_segments_with(
    reset_at: u64,
    period_ms: u64,
    now: u64,
    date_at: impl Fn(u64) -> Option<Date>,
) -> Option<Vec<DaySegment>> {
    let start = reset_at.checked_sub(period_ms)?;
    if !(1..=WEEK).contains(&period_ms) { return None; }
    let x = |t| ((t - start) as f64 / period_ms as f64) as f32;
    let mut cursor = start;
    let mut out = Vec::new();
    while cursor < reset_at && out.len() < 16 {
        let date = date_at(cursor)?;
        let mut last_same = cursor;
        let mut end = reset_at;
        let last_inside = reset_at - 1;
        // Find the local date transition, including 23- and 25-hour DST days.
        while last_same < last_inside {
            let probe = last_same.saturating_add(6 * HOUR).min(last_inside);
            if date_at(probe)? == date { last_same = probe; continue; }
            let mut hi = probe;
            while hi - last_same > 1 {
                let mid = last_same + (hi - last_same) / 2;
                if date_at(mid)? == date { last_same = mid; } else { hi = mid; }
            }
            end = hi;
            break;
        }
        let (_, month, day) = date;
        out.push(DaySegment { label: format!("{month:02}-{day:02}"), start: x(cursor), end: x(end),
            today: cursor <= now && now < end });
        cursor = end;
    }
    (cursor == reset_at).then_some(out)
}

pub fn balance_forecast(snapshot: &Value, meter: &Meter, now: u64, refresh_minutes: u64) -> Option<BalanceForecast> {
    let end = meter.reset_at?;
    let period = meter.period_ms?;
    if !(DAY..=WEEK).contains(&period) { return None; }
    let id = meter.id.as_deref()?;
    let start = end.checked_sub(period)?;
    let points = snapshot["history"].as_array()?.iter().filter_map(|r| {
        if r["provider"] != "codex" { return None; }
        let t = r["timestampMs"].as_u64().filter(|t| (start..=end).contains(t))?;
        let w = r["data"]["windows"].as_array()?.iter().find(|w|
            w["id"] == id && w["periodMs"].as_u64() == Some(period))?;
        let reset = w["resetAt"].as_u64()?;
        if t < reset.saturating_sub(period + 1000) || t > reset.saturating_add(1000) { return None; }
        let used = w["usedPercent"].as_f64().filter(|v| (0.0..=100.0).contains(v))?;
        Some((t, 100.0 - used))
    }).collect();
    let interval = refresh_minutes.clamp(1, 30).saturating_mul(60_000);
    forecast_points(points, now, start, end, interval.saturating_add(interval / 2))
}

fn forecast_points(mut points: Vec<(u64, f64)>, now: u64, start: u64, end: u64, max_age: u64) -> Option<BalanceForecast> {
    if !(start..end).contains(&now) || end - start < DAY { return None; }
    points.sort_by_key(|p| p.0); // stable: the last row at a duplicate timestamp wins
    let mut run = Vec::<(u64, f64)>::new();
    for (i, &p) in points.iter().enumerate() {
        if points.get(i + 1).is_some_and(|next| next.0 == p.0) { continue; }
        if run.last().is_some_and(|last| p.1 > last.1) { run.clear(); }
        run.push(p);
    }
    let (t, balance) = *run.last()?;
    if now.checked_sub(t)? > max_age { return None; }
    let cutoff = t.checked_sub(DAY)?;
    if cutoff < run.first()?.0 { return None; }
    let i = run.partition_point(|p| p.0 < cutoff);
    let (t1, b1) = run[i];
    let beginning = if t1 == cutoff { b1 } else {
        let (t0, b0) = run[i - 1];
        b0 + (b1 - b0) * (cutoff - t0) as f64 / (t1 - t0) as f64
    };
    let rate_per_ms = ((beginning - balance) / DAY as f64).max(0.0);
    let left_ms = (end - now) as f64;
    let until_empty = if rate_per_ms > 0.0 { balance / rate_per_ms } else { f64::INFINITY };
    let depleted = until_empty <= left_ms;
    let horizon = until_empty.min(left_ms);
    let span = (end - start) as f64;
    let x0 = (now - start) as f64 / span;
    let y1 = if depleted { 0.0 } else { (balance - horizon * rate_per_ms).max(0.0) };
    Some(BalanceForecast { from: (x0 as f32, (balance / 100.0) as f32),
        to: ((x0 + horizon / span) as f32, (y1 / 100.0) as f32), depleted })
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn forecast_interpolates_over_gaps_and_stops_at_depletion() {
        let now = 3 * DAY;
        let guide = forecast_points(vec![(now - 25 * HOUR, 60.0), (now - 23 * HOUR, 55.0),
            (now, 5.0)], now, 0, 5 * DAY, 450_000).unwrap();
        assert!(guide.depleted);
        assert_eq!(guide.from.1, 0.05);
        assert_eq!(guide.to.1, 0.0);
        assert!(guide.to.0 > guide.from.0 && guide.to.0 < 1.0);
    }

    #[test]
    fn forecast_suppressed_after_balance_increase_or_when_stale() {
        let now = 3 * DAY;
        assert!(forecast_points(vec![(now - DAY, 50.0), (now - HOUR, 40.0), (now, 60.0)],
            now, 0, 5 * DAY, 450_000).is_none());
        assert!(forecast_points(vec![(now - 2 * DAY, 50.0), (now - 450_001, 40.0)],
            now, 0, 5 * DAY, 450_000).is_none());
    }

    #[test]
    fn weekly_fixture_projects_but_short_window_does_not() {
        let now = 1_800_000_000_000;
        let snapshot = crate::model::demo(now);
        let meters: Vec<_> = crate::model::meters(&snapshot["providers"]["codex"]["data"]).collect();
        let weekly = balance_forecast(&snapshot, &meters[1], now, 5).unwrap();
        assert!((weekly.from.1 - 0.44).abs() < 1e-6 && weekly.to.1 < weekly.from.1);
        assert!(balance_forecast(&snapshot, &meters[0], now, 5).is_none());
    }
}
