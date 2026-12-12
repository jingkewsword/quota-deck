//! Measured consumption and daily aggregation.
use crate::{
    calendar::DaySegment,
    history::{Sample, Span},
};
const HOUR: u64 = 3_600_000;
const HALF_HOUR: u64 = HOUR / 2;
pub const DEFAULT_SMOOTH_MINUTES: u16 = 20;

#[derive(Clone)]
pub struct DailyUsage {
    pub start_ms: u64,
    pub end_ms: u64,
    pub start: f32,
    pub observed_end: f32,
    pub used: f64,
    pub rate: f64,
    pub date: String,
}

/// Adapt #4's daily aggregation, using exact local-midnight boundaries and the
/// same validated history/span as the plotted curves, including previous week.
pub fn daily_usage(runs: &[Vec<Sample>], span: Span, days: &[DaySegment]) -> Vec<DailyUsage> {
    days.iter()
        .filter_map(|day| {
            let mut used = 0.;
            let mut observed = 0u64;
            let mut observed_end = day.start_ms;
            for run in runs {
                for pair in run.windows(2) {
                    let from = pair[0].time.max(day.start_ms);
                    let to = pair[1].time.min(day.end_ms);
                    if to <= from || pair[1].time <= pair[0].time {
                        continue;
                    }
                    used += (pair[0].remaining - pair[1].remaining) * (to - from) as f64
                        / (pair[1].time - pair[0].time) as f64;
                    observed += to - from;
                    observed_end = observed_end.max(to);
                }
            }
            (observed > 0).then(|| DailyUsage {
                start_ms: day.start_ms,
                end_ms: day.end_ms,
                start: day.start,
                observed_end: span.x(observed_end),
                used,
                rate: used * HOUR as f64 / observed as f64,
                date: day.label.clone(),
            })
        })
        .collect()
}

fn interpolate(points: &[(u64, f64)], time: u64, cursor: &mut usize) -> f64 {
    while *cursor + 1 < points.len() && points[*cursor].0 < time {
        *cursor += 1;
    }
    let index = *cursor;
    let (t0, v0) = points[index - 1];
    let (t1, v1) = points[index];
    v0 + (v1 - v0) * (time - t0) as f64 / (t1 - t0) as f64
}

pub fn hourly_rates(run: &[(u64, f64)]) -> Vec<(u64, f64)> {
    hourly_rates_with_smoothing(run, DEFAULT_SMOOTH_MINUTES)
}

fn hourly_rates_with_smoothing(run: &[(u64, f64)], minutes: u16) -> Vec<(u64, f64)> {
    hourly_rates_at(run, minutes, HALF_HOUR)
}

fn hourly_rates_at(run: &[(u64, f64)], minutes: u16, radius_ms: u64) -> Vec<(u64, f64)> {
    if run.len() < 2 {
        return Vec::new();
    }
    let last = run[run.len() - 1].0;
    let (mut left, mut right) = (1, 1);
    let rates: Vec<_> = run
        .iter()
        .filter_map(|&(time, _)| {
            let from = time.checked_sub(radius_ms)?;
            if from < run[0].0 {
                return None;
            }
            let to = time.saturating_add(radius_ms).min(last);
            if to <= from {
                return None;
            }
            Some((
                time,
                (interpolate(run, from, &mut left) - interpolate(run, to, &mut right))
                    * HOUR as f64
                    / (to - from) as f64,
            ))
        })
        .collect();
    let radius = u64::from(minutes.min(240)) * 30_000;
    if radius == 0 || rates.len() < 2 {
        return rates;
    }
    // Each endpoint integrates every complete trapezoid once. Subtract the
    // cumulative areas to avoid rescanning wide windows of dense samples.
    let rates = rates.as_slice();
    let integrate = || {
        let mut i = 1;
        let mut area = 0.;
        move |t: u64| {
            while i + 1 < rates.len() && rates[i].0 < t {
                let (t0, v0) = rates[i - 1];
                let (t1, v1) = rates[i];
                area += (v0 + v1) * (t1 - t0) as f64 / 2.;
                i += 1;
            }
            let (t0, v0) = rates[i - 1];
            let (t1, v1) = rates[i];
            let value = v0 + (v1 - v0) * (t - t0) as f64 / (t1 - t0) as f64;
            area + (v0 + value) * (t - t0) as f64 / 2.
        }
    };
    let (mut left_area, mut right_area) = (integrate(), integrate());
    rates
        .iter()
        .map(|&(time, _)| {
            let from = time.saturating_sub(radius).max(rates[0].0);
            let to = time.saturating_add(radius).min(rates[rates.len() - 1].0);
            (
                time,
                (right_area(to) - left_area(from)).max(0.) / (to - from) as f64,
            )
        })
        .collect()
}

/// Preserve the renderer's established treatment of the first sample in each run.
pub fn measured_rates(samples: &[Vec<Sample>]) -> Vec<Vec<(u64, f64)>> {
    measured_rates_with_smoothing(samples, DEFAULT_SMOOTH_MINUTES)
}

pub fn measured_rates_with_smoothing(
    samples: &[Vec<Sample>],
    minutes: u16,
) -> Vec<Vec<(u64, f64)>> {
    measured_rates_tuned(samples, minutes, 30)
}

pub fn measured_rates_tuned(
    samples: &[Vec<Sample>],
    minutes: u16,
    radius: u16,
) -> Vec<Vec<(u64, f64)>> {
    samples
        .iter()
        .filter_map(|run| {
            let points: Vec<_> = run
                .iter()
                .skip(1)
                .map(|sample| (sample.time, sample.remaining))
                .collect();
            let rates = hourly_rates_at(&points, minutes, u64::from(radius.clamp(1, 180)) * 60_000);
            (!rates.is_empty()).then_some(rates)
        })
        .collect()
}

#[cfg(test)]
mod history_tests {
    use crate::history::{Sample, Span};
    const HOUR: u64 = 3_600_000;
    use crate::rate::daily_usage;
    use crate::{Meter, calendar as chart_parity, history as history_model};
    use serde_json::{Value, json};

    fn meter(period: u64, reset: u64) -> Meter {
        Meter {
            label: "Codex".into(),
            remaining: 90.,
            reset_at: Some(reset),
            id: Some("test".into()),
            period_ms: Some(period),
        }
    }

    fn row(time: u64, reset: u64, period: u64, used: f64) -> Value {
        json!({"provider": "codex", "timestampMs": time, "sampleIntervalMs": HOUR,
            "data": {"windows": [{"id": "test", "resetAt": reset, "periodMs": period, "usedPercent": used}]}})
    }

    #[test]
    fn measured_rate_retains_first_sample_exclusion_and_smoothing() {
        let samples = vec![vec![
            Sample {
                time: 0,
                remaining: 100.,
            },
            Sample {
                time: HOUR,
                remaining: 90.,
            },
            Sample {
                time: 2 * HOUR,
                remaining: 80.,
            },
            Sample {
                time: 3 * HOUR,
                remaining: 70.,
            },
        ]];
        let rates = crate::rate::measured_rates(&samples);
        assert_eq!(rates.len(), 1);
        assert!(rates[0].iter().all(|(_, rate)| (rate - 10.).abs() < 1e-9));
        assert_eq!(rates[0].first().unwrap().0, 2 * HOUR);
    }

    #[test]
    fn irregular_smoothing_matches_time_weighted_reference() {
        // The raw rates at 30, 35, 45 and 60 minutes are 60, 60, 60 and 60
        // for linear input. A final plateau changes the right-hand estimates.
        let points = [(0, 100.), (30, 70.), (35, 65.), (45, 55.), (60, 55.)]
            .map(|(minutes, balance)| (minutes * 60_000u64, balance));
        let rates = crate::rate::hourly_rates(&points);
        assert_eq!(rates.len(), 4);
        let raw = [45., 40. * 60. / 55., 40., 30.];
        for ((_, got), expected) in super::hourly_rates_with_smoothing(&points, 0)
            .iter()
            .zip(raw)
        {
            assert!((got - expected).abs() < 1e-9);
        }
        let wide = super::hourly_rates_with_smoothing(&points, 240);
        assert!(wide.iter().all(|p| (p.1 - wide[0].1).abs() < 1e-9));
        // Independent integration over clipped segments, including both ends.
        for &(t, value) in &rates {
            let x = t as f64 / 60_000.;
            let a = (x - 10.).max(30.);
            let b = (x + 10.).min(60.);
            let times = [30., 35., 45., 60.];
            let mut area = 0.;
            for i in 0..3 {
                let l = a.max(times[i]);
                let r = b.min(times[i + 1]);
                if r > l {
                    let slope = (raw[i + 1] - raw[i]) / (times[i + 1] - times[i]);
                    area += (r - l) * (raw[i] + slope * ((l + r) / 2. - times[i]));
                }
            }
            assert!((value - area / (b - a)).abs() < 1e-9);
        }
    }

    #[test]
    fn previous_span_excludes_current_boundary() {
        let m = meter(5 * HOUR, 200 * HOUR);
        let span = Span::for_meter(&m, true).unwrap();
        assert_eq!((span.start, span.end), (27 * HOUR, 195 * HOUR));
        let rows = [
            row(26 * HOUR, 27 * HOUR, 5 * HOUR, 4.),
            row(29 * HOUR, 30 * HOUR, 5 * HOUR, 5.),
            row(30 * HOUR, 30 * HOUR, 5 * HOUR, 10.),
            row(194 * HOUR, 195 * HOUR, 5 * HOUR, 20.),
            row(195 * HOUR, 200 * HOUR, 5 * HOUR, 1.),
        ];
        let history = history_model::series_in(&rows, &m, true, span);
        assert_eq!(
            history
                .runs
                .iter()
                .flatten()
                .map(|s| s.time)
                .collect::<Vec<_>>(),
            [29 * HOUR, 30 * HOUR, 194 * HOUR]
        );
    }

    #[test]
    fn daily_rate_uses_observed_time_and_does_not_bridge_gaps_or_resets() {
        let period = 5 * HOUR;
        let m = meter(period, 29 * HOUR);
        let span = Span {
            start: 0,
            end: 24 * HOUR,
            previous: true,
        };
        let rows = [
            row(2 * HOUR, 5 * HOUR, period, 2.),
            row(3 * HOUR, 5 * HOUR, period, 6.),
            row(5 * HOUR, 5 * HOUR, period, 16.), // gap: do not add 10%
            row(6 * HOUR, 10 * HOUR, period, 3.), // quota reset
            row(7 * HOUR, 10 * HOUR, period, 6.),
        ];
        let history = history_model::series_in(&rows, &m, true, span);
        let days = chart_parity::day_segments_with(span.end, span.duration(), span.end, |_| {
            Some((2026, 6, 12))
        })
        .unwrap();
        let daily = daily_usage(&history.runs, span, &days);
        assert_eq!(daily.len(), 1);
        assert_eq!(daily[0].used, 7.);
        assert_eq!(daily[0].rate, 3.5);
        assert_eq!(daily[0].observed_end, span.x(7 * HOUR));
    }

    #[test]
    fn local_midnight_splits_observed_consumption_with_exact_bounds() {
        let start = 50 * HOUR;
        let midnight = start + 90 * 60_000 + 113;
        let end = start + 3 * HOUR;
        let span = Span {
            start,
            end,
            previous: false,
        };
        let days = chart_parity::day_segments_with(end, span.duration(), end, |t| {
            Some((2026, 12, if t < midnight { 10 } else { 11 }))
        })
        .unwrap();
        let history = vec![vec![
            Sample {
                time: midnight - HOUR / 2,
                remaining: 90.,
            },
            Sample {
                time: midnight + HOUR / 2,
                remaining: 70.,
            },
        ]];
        let daily = daily_usage(&history, span, &days);
        assert_eq!(days[0].end_ms, midnight);
        assert_eq!(daily.iter().map(|d| d.used).collect::<Vec<_>>(), [10., 10.]);
        assert_eq!(daily.iter().map(|d| d.rate).collect::<Vec<_>>(), [20., 20.]);
        assert_eq!(daily[0].observed_end, daily[1].start);
    }
}
