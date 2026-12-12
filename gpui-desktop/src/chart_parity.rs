use crate::model::Meter;
use serde_json::Value;

const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;
const WEEK: u64 = 7 * DAY;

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

pub use quota_model::calendar::{DaySegment, day_segments_with};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BalanceForecast {
    pub from: (f32, f32),
    pub to: (f32, f32),
    pub depleted: bool,
    pub preliminary: bool,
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
            start_ms: cursor,
            end_ms: hi,
        });
        if hi <= cursor { return Vec::new(); }
        cursor = hi;
    }
    if cursor == reset_at { result } else { Vec::new() }
}

pub fn balance_forecast(snapshot: &Value, meter: &Meter, now: u64, refresh_minutes: u64) -> Option<BalanceForecast> {
    let end = meter.reset_at?;
    let period = meter.period_ms?;
    let short = period == 5 * HOUR;
    if !short && !(DAY..=WEEK).contains(&period) { return None; }
    let id = meter.id.as_deref()?;
    let start = end.checked_sub(period)?;
    let points = snapshot["history"].as_array()?.iter().filter_map(|r| {
        if r["provider"] != "codex" { return None; }
        let t = r["timestampMs"].as_u64().filter(|t| (start..=end).contains(t))?;
        let w = r["data"]["windows"].as_array()?.iter().find(|w|
            w["id"] == id && w["periodMs"].as_u64() == Some(period))?;
        let reset = w["resetAt"].as_u64()?;
        // A weekly reset can drift by one second. Never borrow the previous
        // cycle's last point to qualify a newly reset window for an early line.
        if (short && reset != end) || (period == WEEK && reset.abs_diff(end) > 1_000) {
            return None;
        }
        if t < reset.saturating_sub(period + 1000) || t > reset.saturating_add(1000) { return None; }
        let used = w["usedPercent"].as_f64().filter(|v| (0.0..=100.0).contains(v))?;
        Some(BalanceSample {
            time: t,
            balance: 100.0 - used,
            interval: r["sampleIntervalMs"].as_u64().unwrap_or(300_000).min(HOUR),
        })
    }).collect();
    let interval = refresh_minutes.clamp(1, 30).saturating_mul(60_000);
    forecast_points(points, now, start, end, interval.saturating_add(interval / 2))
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

fn balance_depletion_time(forecast: BalanceForecast, start: u64, end: u64) -> Option<u64> {
    let duration = end.checked_sub(start)?;
    forecast.depleted.then(|| start.saturating_add(
        (duration as f64 * f64::from(forecast.to.0)).round() as u64))
}

#[derive(Clone, Copy)]
struct BalanceSample {
    time: u64,
    balance: f64,
    interval: u64,
}

/// Short histories need distributed usage. Gaps count towards elapsed time,
/// but cannot establish either observation coverage or a measured decline.
fn weekly_lookback(run: &[BalanceSample]) -> Option<u64> {
    let first = run.first()?;
    let last = run.last()?;
    let span = last.time - first.time;
    if span >= 12 * HOUR {
        return Some(span.min(DAY));
    }
    if span < 4 * HOUR || first.balance <= last.balance {
        return None;
    }

    let mut observed_ms = 0;
    let mut observed_drop = 0.;
    let mut first_drop = None;
    let mut last_drop = 0;
    for pair in run.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let elapsed = b.time - a.time;
        if elapsed > b.interval + b.interval / 2 {
            continue;
        }
        observed_ms += elapsed;
        if b.balance < a.balance {
            first_drop.get_or_insert(b.time);
            last_drop = b.time;
            observed_drop += a.balance - b.balance;
        }
    }
    let distributed = last_drop - first_drop? >= span / 3;
    (distributed && observed_ms * 2 >= span && observed_drop * 2. >= first.balance - last.balance)
        .then_some(span)
}

fn forecast_points(mut points: Vec<BalanceSample>, now: u64, start: u64, end: u64, max_age: u64) -> Option<BalanceForecast> {
    if !(start..end).contains(&now) { return None; }
    let period = end - start;
    points.sort_by_key(|p| p.time); // stable: the last row at a duplicate timestamp wins
    points.dedup_by(|later, earlier| {
        if later.time != earlier.time { return false; }
        *earlier = *later;
        true
    });
    let run_start = points.windows(2).rposition(|p| p[1].balance > p[0].balance)
        .map_or(0, |i| i + 1);
    let run = &points[run_start..];
    let &BalanceSample { time: t, balance, .. } = run.last()?;
    if now.checked_sub(t)? > max_age { return None; }
    let lookback = match period {
        WEEK => weekly_lookback(run)?,
        DAY..=WEEK => DAY,
        p if p == 5 * HOUR => HOUR,
        _ => return None,
    };
    let cutoff = t.checked_sub(lookback)?;
    if cutoff < run.first()?.time { return None; }
    let i = run.partition_point(|p| p.time < cutoff);
    if period == 5 * HOUR {
        // Preserve the one-hour continuous rule for the five-hour meter.
        let first = if run[i].time == cutoff { i } else { i - 1 };
        let tail = &run[first..];
        if tail.len() < 3 || tail.windows(2).any(|p| p[1].time - p[0].time > max_age) { return None; }
    }
    let right = run[i];
    let beginning = if right.time == cutoff { right.balance } else {
        let left = run[i - 1];
        let fraction = (cutoff - left.time) as f64 / (right.time - left.time) as f64;
        left.balance + (right.balance - left.balance) * fraction
    };
    let rate_per_ms = ((beginning - balance) / lookback as f64).max(0.0);
    let left_ms = (end - now) as f64;
    let until_empty = if rate_per_ms > 0.0 { balance / rate_per_ms } else { f64::INFINITY };
    let depleted = until_empty <= left_ms;
    let horizon = until_empty.min(left_ms);
    let span = (end - start) as f64;
    let x0 = (now - start) as f64 / span;
    let y1 = if depleted { 0.0 } else { (balance - horizon * rate_per_ms).max(0.0) };
    Some(BalanceForecast { from: (x0 as f32, (balance / 100.0) as f32),
        to: ((x0 + horizon / span) as f32, (y1 / 100.0) as f32), depleted,
        preliminary: period == WEEK && lookback < DAY })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(points: Vec<(u64, f64)>, now: u64, start: u64, end: u64, max_age: u64) -> Option<BalanceForecast> {
        let samples = points.into_iter().map(|(time, balance)| BalanceSample {
            time, balance, interval: HOUR,
        }).collect();
        forecast_points(samples, now, start, end, max_age)
    }

    #[test]
    fn balance_label_distinguishes_depletion_from_remaining_at_reset() {
        let forecast = BalanceForecast { from: (0.25, 0.5), to: (1., 0.25), depleted: false, preliminary: false };
        assert_eq!(balance_depletion_time(forecast, 0, DAY), None);
        let forecast = BalanceForecast { to: (0.5, 0.), depleted: true, ..forecast };
        assert_eq!(balance_depletion_time(forecast, HOUR, DAY + HOUR), Some(DAY / 2 + HOUR));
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

    #[test]
    fn forecast_interpolates_over_gaps_and_stops_at_depletion() {
        let now = 3 * DAY;
        let guide = project(vec![(now - 25 * HOUR, 60.0), (now - 23 * HOUR, 55.0),
            (now, 5.0)], now, 0, 5 * DAY, 450_000).unwrap();
        assert!(guide.depleted);
        assert_eq!(guide.from.1, 0.05);
        assert_eq!(guide.to.1, 0.0);
        assert!(guide.to.0 > guide.from.0 && guide.to.0 < 1.0);
    }

    #[test]
    fn forecast_suppressed_after_balance_increase_or_when_stale() {
        let now = 3 * DAY;
        assert!(project(vec![(now - DAY, 50.0), (now - HOUR, 40.0), (now, 60.0)],
            now, 0, 5 * DAY, 450_000).is_none());
        assert!(project(vec![(now - 2 * DAY, 50.0), (now - 450_001, 40.0)],
            now, 0, 5 * DAY, 450_000).is_none());
    }

    #[test]
    fn short_forecast_stays_in_current_window_and_requires_continuity() {
        let minute = HOUR / 60;
        let start = 10 * HOUR;
        let now = start + 2 * HOUR;
        let end = start + 5 * HOUR;
        let mut points: Vec<_> = (0..=12).map(|i| (now - HOUR + i * 5 * minute, 45. - i as f64 * 2.5)).collect();
        let green = project(points.clone(), now, start, end, 8 * minute).unwrap();
        assert!(green.depleted);
        assert_eq!(green.to, (0.5, 0.));
        assert!(project(points.clone(), now + 9 * minute, start, end, 8 * minute).is_none());
        points.remove(6);
        assert!(project(points.clone(), now, start, end, 8 * minute).is_none());
        points.push((now, 70.));
        assert!(project(points, now, start, end, 8 * minute).is_none());
    }

    #[test]
    fn weekly_replay_uses_elapsed_time_until_the_full_day_is_available() {
        let mut steady = Vec::new();
        for hour in 0..=24 {
            let now = hour * HOUR;
            steady.push((now, 80. - hour as f64));
            let line = project(steady.clone(), now, 0, WEEK, 450_000);
            if hour < 4 {
                assert!(line.is_none());
                continue;
            }
            let line = line.unwrap();
            assert_eq!(line.preliminary, hour < 24);
            assert!(line.depleted);
            assert!((line.to.0 - 80. / 168.).abs() < 1e-6);
        }
        // At hour 25 the first hour has rolled out, including its large drop.
        let rows = vec![(0, 100.), (2 * HOUR, 84.), (25 * HOUR, 80.)];
        let line = project(rows, 25 * HOUR, 0, WEEK, 450_000).unwrap();
        assert!(!line.preliminary && !line.depleted);
        // Interpolated balance at hour 1 is 92%, hence 0.5 pp/h for 143h.
        assert!((line.to.1 - 0.085).abs() < 1e-6);
    }

    #[test]
    fn short_weekly_estimates_require_observed_distributed_use() {
        let at = 8 * HOUR;
        let burst = (0..=8).map(|i| (i * HOUR, if i < 4 { 90. } else { 60. })).collect();
        assert!(project(burst, at, 0, WEEK, 450_000).is_none());
        let sparse = vec![(0, 90.), (HOUR, 85.), (7 * HOUR, 85.), (at, 80.)];
        assert!(project(sparse, at, 0, WEEK, 450_000).is_none());
        let gap = |after| vec![(0, 90.), (HOUR, 89.), (2 * HOUR, 88.),
                               (6 * HOUR, after), (7 * HOUR, after - 1.), (at, after - 2.)];
        assert!(project(gap(60.), at, 0, WEEK, 450_000).is_none());
        let line = project(gap(86.), at, 0, WEEK, 450_000).unwrap();
        assert!(line.preliminary);
        assert!((line.to.0 - 120. / 168.).abs() < 1e-6);
    }

    #[test]
    fn half_day_allows_gaps_but_never_crosses_a_recovery_or_uses_stale_data() {
        let now = WEEK - 2 * HOUR;
        let rows = vec![(now - 12 * HOUR, 90.), (now, 50.), (now, 66.)];
        let line = project(rows.clone(), now, 0, WEEK, 450_000).unwrap();
        assert!(line.preliminary && !line.depleted);
        assert!((line.to.1 - 0.62).abs() < 1e-6);
        #[cfg(windows)]
        assert_eq!(balance_forecast_label(line, 0, WEEK).unwrap(), "初估重置时剩余 62.0%");
        assert!(project(rows.clone(), now + 450_001, 0, WEEK, 450_000).is_none());
        assert!(project(rows.clone(), WEEK, 0, WEEK, 450_000).is_none());
        let mut recovered = rows;
        recovered.push((now - HOUR, 40.));
        assert!(project(recovered, now, 0, WEEK, 450_000).is_none());
    }

    #[test]
    fn weekly_estimates_respect_reset_tolerance_and_recorded_sampling_intervals() {
        let now = 6 * HOUR;
        let meter = Meter { id: Some("weekly".into()), label: "Week".into(), remaining: 84.,
            period_ms: Some(WEEK), reset_at: Some(WEEK) };
        let snapshot = |drift: u64, interval: u64| {
            let rows: Vec<_> = (0..=6).map(|i| serde_json::json!({
                "provider": "codex", "timestampMs": i * HOUR, "sampleIntervalMs": interval,
                "data": {"windows": [{"id": "weekly", "periodMs": WEEK, "usedPercent": 10 + i,
                    "resetAt": if i < 3 { WEEK - drift } else { WEEK }}]}
            })).collect();
            serde_json::json!({"history": rows})
        };
        assert!(balance_forecast(&snapshot(1_000, HOUR), &meter, now, 5).unwrap().preliminary);
        assert!(balance_forecast(&snapshot(1_001, HOUR), &meter, now, 5).is_none());
        assert!(balance_forecast(&snapshot(0, 300_000), &meter, now, 5).is_none());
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
