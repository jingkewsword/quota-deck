//! Balance projections are read-only. Backfilled geometry never enters a forecast.

use quota_model::{Meter, observation::Observations};
use serde_json::Value;

const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;
const WEEK: u64 = 7 * DAY;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BalanceForecast {
    pub from: (f32, f32),
    pub to: (f32, f32),
    pub depleted: bool,
    pub preliminary: bool,
    pub lookback_ms: u64,
    /// Percentage points per hour, before mapping to screen coordinates.
    pub rate_per_hour: f64,
}

/// Display-only extrapolation of the first observed decline, bounded by the
/// current quota window. No estimate is made from a flat or rising segment.
pub fn balance_start_projection(run: &[(f32, f32)]) -> Option<(f32, f32)> {
    let &(x0, y0) = run.first()?;
    if !(0. ..1.).contains(&y0) || !(0. ..=1.).contains(&x0) {
        return None;
    }
    let &(x1, y1) = run.iter().skip(1).find(|&&(x, y)| x > x0 && y < y0)?;
    let decline = (y0 - y1) / (x1 - x0);
    if !decline.is_finite() || decline <= 0. {
        return None;
    }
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

/// Use the first descending run and any linked gaps, never a reset.
pub fn backfill(
    input: &Observations,
    meter: &Meter,
    history: &quota_model::history::History,
    span: quota_model::history::Span,
) -> Option<(f32, f32)> {
    use quota_model::history::BreakKind;
    if span.previous {
        return None;
    }
    let mut points = Vec::new();
    for (i, run) in history.runs.iter().enumerate() {
        if i > 0 {
            let a = history.runs[i - 1].last()?;
            let b = run.first()?;
            if !history.breaks.iter().any(|gap| {
                matches!(gap.kind, BreakKind::Gap)
                    && gap.from.time == a.time
                    && gap.to.time == b.time
            }) {
                break;
            }
        }
        points.extend(
            run.iter()
                .map(|s| (span.x(s.time), (s.remaining / 100.) as f32)),
        );
    }
    let first = *points.first()?;
    balance_start_projection(&points).or_else(|| infer_from(input, meter, first))
}

/// A display-only starting estimate; historical cycles supply a slope, never samples.
pub fn inferred_start(snapshot: &Value, meter: &Meter, first: (f32, f32)) -> Option<(f32, f32)> {
    infer_from(&Observations::codex(snapshot), meter, first)
}

pub fn infer_from(input: &Observations, meter: &Meter, first: (f32, f32)) -> Option<(f32, f32)> {
    if first.1 >= 1. || first.0 < 0. {
        return None;
    }
    if first.0 <= 0.1 {
        return Some((0., 1.));
    }
    let (end, period, id) = (meter.reset_at?, meter.period_ms?, meter.id.as_deref()?);
    let start = end.checked_sub(period)?;
    let first_time = start + (first.0 as f64 * period as f64) as u64;
    let mut samples: Vec<_> = input
        .window(id, period)
        .map(|p| (p.time, p.used, p.reset, p.interval))
        .collect();
    samples.sort_by_key(|s| s.0);
    let slope = samples
        .windows(2)
        .filter_map(|pair| {
            let (a, b) = (pair[0], pair[1]);
            let dt = b.0.checked_sub(a.0)?;
            if dt == 0
                || dt > b.3.saturating_add(b.3 / 2)
                || a.2.abs_diff(b.2) > 1_000
                || b.1 <= a.1
            {
                return None;
            }
            Some((
                a.0.abs_diff(first_time).min(b.0.abs_diff(first_time)),
                (b.1 - a.1) / 100. * period as f64 / dt as f64,
            ))
        })
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, slope)| slope)
        .unwrap_or(0.);
    if !slope.is_finite() || slope <= 0. {
        return Some((0., 1.));
    }
    Some((
        ((first.0 as f64 - (1. - first.1 as f64) / slope).max(0.)) as f32,
        1.,
    ))
}

pub fn balance_forecast(
    snapshot: &Value,
    meter: &Meter,
    now: u64,
    refresh_minutes: u64,
) -> Option<BalanceForecast> {
    forecast_from(&Observations::codex(snapshot), meter, now, refresh_minutes)
}

pub fn forecast_from(
    input: &Observations,
    meter: &Meter,
    now: u64,
    refresh_minutes: u64,
) -> Option<BalanceForecast> {
    forecast_tuned(input, meter, now, refresh_minutes, None, 1.5)
}

pub fn forecast_tuned(
    input: &Observations,
    meter: &Meter,
    now: u64,
    refresh_minutes: u64,
    hours: Option<u16>,
    gap_factor: f64,
) -> Option<BalanceForecast> {
    let end = meter.reset_at?;
    let period = meter.period_ms?;
    let short = period == 5 * HOUR;
    if !short && !(DAY..=WEEK).contains(&period) {
        return None;
    }
    let id = meter.id.as_deref()?;
    let start = end.checked_sub(period)?;
    let points = input
        .window(id, period)
        .filter(|p| {
            (start..=end).contains(&p.time)
                && (!short || p.reset == end)
                && (period != WEEK || p.reset.abs_diff(end) <= 1000)
        })
        .map(|p| BalanceSample {
            time: p.time,
            balance: 100. - p.used,
            interval: p.interval.min(HOUR),
        })
        .collect();
    let interval = refresh_minutes.clamp(1, 60).saturating_mul(60_000);
    forecast_points(
        points,
        now,
        start,
        end,
        (interval as f64 * gap_factor.clamp(1., 5.)) as u64,
        hours,
    )
}

pub fn balance_depletion_time(forecast: BalanceForecast, start: u64, end: u64) -> Option<u64> {
    let duration = end.checked_sub(start)?;
    forecast
        .depleted
        .then(|| start.saturating_add((duration as f64 * f64::from(forecast.to.0)).round() as u64))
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

fn forecast_points(
    mut points: Vec<BalanceSample>,
    now: u64,
    start: u64,
    end: u64,
    max_age: u64,
    hours: Option<u16>,
) -> Option<BalanceForecast> {
    if !(start..end).contains(&now) {
        return None;
    }
    let period = end - start;
    points.sort_by_key(|p| p.time); // stable: the last row at a duplicate timestamp wins
    points.dedup_by(|later, earlier| {
        if later.time != earlier.time {
            return false;
        }
        *earlier = *later;
        true
    });
    let run_start = points
        .windows(2)
        .rposition(|p| p[1].balance > p[0].balance)
        .map_or(0, |i| i + 1);
    let run = &points[run_start..];
    let &BalanceSample {
        time: t, balance, ..
    } = run.last()?;
    if now.checked_sub(t)? > max_age {
        return None;
    }
    let lookback = match period {
        _ if hours.is_some() => t
            .checked_sub(run.first()?.time)?
            .min(u64::from(hours?.clamp(1, 168)) * HOUR),
        WEEK => weekly_lookback(run)?,
        DAY..=WEEK => DAY,
        p if p == 5 * HOUR => HOUR,
        _ => return None,
    };
    if lookback == 0 {
        return None;
    }
    let cutoff = t.checked_sub(lookback)?;
    if cutoff < run.first()?.time {
        return None;
    }
    let i = run.partition_point(|p| p.time < cutoff);
    if period == 5 * HOUR && hours.is_none() {
        // Preserve the one-hour continuous rule for the five-hour meter.
        let first = if run[i].time == cutoff { i } else { i - 1 };
        let tail = &run[first..];
        if tail.len() < 3 || tail.windows(2).any(|p| p[1].time - p[0].time > max_age) {
            return None;
        }
    }
    let right = run[i];
    let beginning = if right.time == cutoff {
        right.balance
    } else {
        let left = run[i - 1];
        let fraction = (cutoff - left.time) as f64 / (right.time - left.time) as f64;
        left.balance + (right.balance - left.balance) * fraction
    };
    let rate_per_ms = ((beginning - balance) / lookback as f64).max(0.0);
    let left_ms = (end - now) as f64;
    let until_empty = if rate_per_ms > 0.0 {
        balance / rate_per_ms
    } else {
        f64::INFINITY
    };
    let depleted = until_empty <= left_ms;
    let horizon = until_empty.min(left_ms);
    let span = (end - start) as f64;
    let x0 = (now - start) as f64 / span;
    let y1 = if depleted {
        0.0
    } else {
        (balance - horizon * rate_per_ms).max(0.0)
    };
    Some(BalanceForecast {
        from: (x0 as f32, (balance / 100.0) as f32),
        to: ((x0 + horizon / span) as f32, (y1 / 100.0) as f32),
        depleted,
        lookback_ms: lookback,
        rate_per_hour: rate_per_ms * HOUR as f64,
        preliminary: period == WEEK && lookback < DAY,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(
        points: Vec<(u64, f64)>,
        now: u64,
        start: u64,
        end: u64,
        max_age: u64,
    ) -> Option<BalanceForecast> {
        let samples = points
            .into_iter()
            .map(|(time, balance)| BalanceSample {
                time,
                balance,
                interval: HOUR,
            })
            .collect();
        forecast_points(samples, now, start, end, max_age, None)
    }

    #[test]
    fn balance_label_distinguishes_depletion_from_remaining_at_reset() {
        let forecast = BalanceForecast {
            from: (0.25, 0.5),
            to: (1., 0.25),
            depleted: false,
            preliminary: false,
            lookback_ms: DAY,
            rate_per_hour: 0.,
        };
        assert_eq!(balance_depletion_time(forecast, 0, DAY), None);
        let forecast = BalanceForecast {
            to: (0.5, 0.),
            depleted: true,
            ..forecast
        };
        assert_eq!(
            balance_depletion_time(forecast, HOUR, DAY + HOUR),
            Some(DAY / 2 + HOUR)
        );
    }

    #[test]
    fn forecast_interpolates_over_gaps_and_stops_at_depletion() {
        let now = 3 * DAY;
        let guide = project(
            vec![(now - 25 * HOUR, 60.0), (now - 23 * HOUR, 55.0), (now, 5.0)],
            now,
            0,
            5 * DAY,
            450_000,
        )
        .unwrap();
        assert!(guide.depleted);
        assert_eq!(guide.from.1, 0.05);
        assert_eq!(guide.to.1, 0.0);
        assert!(guide.to.0 > guide.from.0 && guide.to.0 < 1.0);
    }

    #[test]
    fn forecast_suppressed_after_balance_increase_or_when_stale() {
        let now = 3 * DAY;
        assert!(
            project(
                vec![(now - DAY, 50.0), (now - HOUR, 40.0), (now, 60.0)],
                now,
                0,
                5 * DAY,
                450_000
            )
            .is_none()
        );
        assert!(
            project(
                vec![(now - 2 * DAY, 50.0), (now - 450_001, 40.0)],
                now,
                0,
                5 * DAY,
                450_000
            )
            .is_none()
        );
    }

    #[test]
    fn short_forecast_stays_in_current_window_and_requires_continuity() {
        let minute = HOUR / 60;
        let start = 10 * HOUR;
        let now = start + 2 * HOUR;
        let end = start + 5 * HOUR;
        let mut points: Vec<_> = (0..=12)
            .map(|i| (now - HOUR + i * 5 * minute, 45. - i as f64 * 2.5))
            .collect();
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
        let burst = (0..=8)
            .map(|i| (i * HOUR, if i < 4 { 90. } else { 60. }))
            .collect();
        assert!(project(burst, at, 0, WEEK, 450_000).is_none());
        let sparse = vec![(0, 90.), (HOUR, 85.), (7 * HOUR, 85.), (at, 80.)];
        assert!(project(sparse, at, 0, WEEK, 450_000).is_none());
        let gap = |after| {
            vec![
                (0, 90.),
                (HOUR, 89.),
                (2 * HOUR, 88.),
                (6 * HOUR, after),
                (7 * HOUR, after - 1.),
                (at, after - 2.),
            ]
        };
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
        assert!((line.rate_per_hour - 2.).abs() < 1e-9);
        assert!(project(rows.clone(), now + 450_001, 0, WEEK, 450_000).is_none());
        assert!(project(rows.clone(), WEEK, 0, WEEK, 450_000).is_none());
        let mut recovered = rows;
        recovered.push((now - HOUR, 40.));
        assert!(project(recovered, now, 0, WEEK, 450_000).is_none());
    }

    #[test]
    fn weekly_estimates_respect_reset_tolerance_and_recorded_sampling_intervals() {
        let now = 6 * HOUR;
        let meter = Meter {
            id: Some("weekly".into()),
            label: "Week".into(),
            remaining: 84.,
            period_ms: Some(WEEK),
            reset_at: Some(WEEK),
        };
        let snapshot = |drift: u64, interval: u64| {
            let rows: Vec<_> = (0..=6).map(|i| serde_json::json!({
                "provider": "codex", "timestampMs": i * HOUR, "sampleIntervalMs": interval,
                "data": {"windows": [{"id": "weekly", "periodMs": WEEK, "usedPercent": 10 + i,
                    "resetAt": if i < 3 { WEEK - drift } else { WEEK }}]}
            })).collect();
            serde_json::json!({"history": rows})
        };
        assert!(
            balance_forecast(&snapshot(1_000, HOUR), &meter, now, 5)
                .unwrap()
                .preliminary
        );
        assert!(balance_forecast(&snapshot(1_001, HOUR), &meter, now, 5).is_none());
        assert!(balance_forecast(&snapshot(0, 300_000), &meter, now, 5).is_none());
    }
}
