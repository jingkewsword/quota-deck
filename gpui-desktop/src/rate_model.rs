//! Original Electron consumption-rate semantics, independent of GPUI drawing.
use crate::{chart_parity::DaySegment, history_model::{self, Sample, Span}, model::Meter};
use serde_json::Value;

const HOUR: u64 = 3_600_000;
const HALF_HOUR: u64 = HOUR / 2;
const TEN_MINUTES: u64 = 600_000;

pub struct RateChart {
    pub runs: Vec<Vec<(f32, f32)>>,
    pub max_per_hour: f64,
    pub recommendation: Option<(f32, f32)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(windows, derive(serde::Deserialize, serde::Serialize))]
pub enum DailyUsageMode {
    #[default]
    Off,
    Percent,
    Rate,
}

#[cfg(windows)]
impl DailyUsageMode {
    pub const ALL: [(Self, &'static str); 3] = [
        (Self::Off, "关闭"), (Self::Percent, "开启（%）"), (Self::Rate, "开启（% / h）"),
    ];
}

pub struct DailyUsage {
    pub start: f32,
    pub observed_end: f32,
    pub used: f64,
    pub rate: f64,
    pub date: String,
}

/// Adapt #4's daily aggregation, using exact local-midnight boundaries and the
/// same validated history/span as the plotted curves, including previous week.
pub fn daily_usage(runs: &[Vec<Sample>], span: Span, days: &[DaySegment]) -> Vec<DailyUsage> {
    days.iter().filter_map(|day| {
        let mut used = 0.;
        let mut observed = 0u64;
        let mut observed_end = day.start_ms;
        for run in runs {
            for pair in run.windows(2) {
                let from = pair[0].time.max(day.start_ms);
                let to = pair[1].time.min(day.end_ms);
                if to <= from || pair[1].time <= pair[0].time { continue; }
                used += (pair[0].remaining - pair[1].remaining) * (to - from) as f64
                    / (pair[1].time - pair[0].time) as f64;
                observed += to - from;
                observed_end = observed_end.max(to);
            }
        }
        (observed > 0).then(|| DailyUsage {
            start: day.start, observed_end: span.x(observed_end), used,
            rate: used * HOUR as f64 / observed as f64, date: day.label.clone(),
        })
    }).collect()
}

impl RateChart {
    pub fn include_daily_rates(&mut self, days: &[DailyUsage]) {
        let next = days.iter().fold(self.max_per_hour, |max, day| max.max(day.rate.ceil()));
        let scale = (self.max_per_hour / next) as f32;
        for point in self.runs.iter_mut().flatten() { point.1 *= scale; }
        if let Some((_, y)) = &mut self.recommendation { *y *= scale; }
        self.max_per_hour = next;
    }
}

fn interpolate(points: &[(u64, f64)], time: u64) -> f64 {
    let index = points.partition_point(|p| p.0 < time).clamp(1, points.len() - 1);
    let (t0, v0) = points[index - 1];
    let (t1, v1) = points[index];
    v0 + (v1 - v0) * (time - t0) as f64 / (t1 - t0) as f64
}

fn hourly_rates(run: &[(u64, f64)]) -> Vec<(u64, f64)> {
    if run.len() < 2 { return Vec::new(); }
    let last = run[run.len() - 1].0;
    let rates: Vec<_> = run.iter().filter_map(|&(time, _)| {
        let from = time.checked_sub(HALF_HOUR)?;
        if from < run[0].0 { return None; }
        let to = time.saturating_add(HALF_HOUR).min(last);
        if to <= from { return None; }
        Some((time, (interpolate(run, from) - interpolate(run, to)) * HOUR as f64 / (to - from) as f64))
    }).collect();
    rates.iter().map(|&(time, value)| {
        let from = time.saturating_sub(TEN_MINUTES).max(rates[0].0);
        let to = time.saturating_add(TEN_MINUTES).min(rates[rates.len() - 1].0);
        if from == to { return (time, value); }
        let mut area = 0.;
        for pair in rates.windows(2) {
            let (t0, v0) = pair[0];
            let (t1, v1) = pair[1];
            if t1 <= from || t0 >= to { continue; }
            let a = t0.max(from);
            let b = t1.min(to);
            let va = v0 + (v1 - v0) * (a - t0) as f64 / (t1 - t0) as f64;
            let vb = v0 + (v1 - v0) * (b - t0) as f64 / (t1 - t0) as f64;
            area += (va + vb) * (b - a) as f64 / 2.;
        }
        (time, area / (to - from) as f64)
    }).collect()
}

pub fn chart(snapshot: &Value, meter: &Meter, now: u64, show_recommendation: bool) -> Option<RateChart> {
    chart_rows(snapshot["history"].as_array()?, meter, now, show_recommendation, true)
}

pub fn chart_rows(rows: &[Value], meter: &Meter, now: u64, show_recommendation: bool, codex_only: bool) -> Option<RateChart> {
    let span = Span::for_meter(meter, false)?;
    let history = history_model::series_in(rows, meter, codex_only, span);
    Some(chart_runs(&history.runs, span, now, show_recommendation))
}

pub fn chart_runs(samples: &[Vec<Sample>], span: Span, now: u64, show_recommendation: bool) -> RateChart {
    let start = span.start;
    let end = span.end;
    let period = span.duration();
    let runs: Vec<Vec<(u64, f64)>> = samples.iter()
        .map(|run| run.iter().map(|sample| (sample.time, sample.remaining)).collect()).collect();
    let rates: Vec<_> = runs.iter().filter_map(|run| {
        let valid = run.get(1..).unwrap_or_default();
        let result = hourly_rates(valid);
        (!result.is_empty()).then_some(result)
    }).collect();
    let recommendation = runs.last().and_then(|run| run.last()).and_then(|p| {
        (show_recommendation && !span.previous && (start..end).contains(&now))
            .then(|| (p.1.max(0.) * HOUR as f64 / (end - now) as f64, now))
    });
    let max = rates.iter().flatten().fold(1.0_f64, |m, p| m.max(p.1.ceil()))
        .max(recommendation.map_or(1., |(value, _)| value.ceil()));
    RateChart {
        runs: rates.into_iter().map(|run| run.into_iter().map(|(t, rate)|
            (((t - start) as f64 / period as f64) as f32, (rate / max) as f32)).collect()).collect(),
        max_per_hour: max,
        recommendation: recommendation.map(|(rate, time)|
            (((time - start) as f64 / period as f64) as f32, (rate / max) as f32)),
    }
}

#[cfg(test)]
mod history_tests {
    use super::*;
    use crate::chart_parity;
    use serde_json::json;

    fn meter(period: u64, reset: u64) -> Meter {
        Meter { label: "Codex".into(), remaining: 90., reset_at: Some(reset),
            id: Some("test".into()), period_ms: Some(period) }
    }

    fn row(time: u64, reset: u64, period: u64, used: f64) -> Value {
        json!({"provider": "codex", "timestampMs": time, "sampleIntervalMs": HOUR,
            "data": {"windows": [{"id": "test", "resetAt": reset, "periodMs": period, "usedPercent": used}]}})
    }

    #[test]
    fn previous_span_excludes_current_boundary_and_never_recommends() {
        let m = meter(5 * HOUR, 200 * HOUR);
        let span = Span::for_meter(&m, true).unwrap();
        assert_eq!((span.start, span.end), (27 * HOUR, 195 * HOUR));
        let rows = [row(26 * HOUR, 27 * HOUR, 5 * HOUR, 4.),
            row(29 * HOUR, 30 * HOUR, 5 * HOUR, 5.), row(30 * HOUR, 30 * HOUR, 5 * HOUR, 10.),
            row(194 * HOUR, 195 * HOUR, 5 * HOUR, 20.), row(195 * HOUR, 200 * HOUR, 5 * HOUR, 1.)];
        let history = history_model::series_in(&rows, &m, true, span);
        assert_eq!(history.runs.iter().flatten().map(|s| s.time).collect::<Vec<_>>(),
            [29 * HOUR, 30 * HOUR, 194 * HOUR]);
        assert!(chart_runs(&history.runs, span, 194 * HOUR, true).recommendation.is_none());
        assert_eq!(crate::model::balance_chart_in(&json!({"history": rows}), &m, Some(span)).runs.len(), 2);
    }

    #[test]
    fn daily_rate_uses_observed_time_and_does_not_bridge_gaps_or_resets() {
        let period = 5 * HOUR;
        let m = meter(period, 29 * HOUR);
        let span = Span { start: 0, end: 24 * HOUR, previous: true };
        let rows = [row(2 * HOUR, 5 * HOUR, period, 2.),
            row(3 * HOUR, 5 * HOUR, period, 6.),
            row(5 * HOUR, 5 * HOUR, period, 16.), // gap: do not add 10%
            row(6 * HOUR, 10 * HOUR, period, 3.), // quota reset
            row(7 * HOUR, 10 * HOUR, period, 6.)];
        let history = history_model::series_in(&rows, &m, true, span);
        let days = chart_parity::day_segments_with(span.end, span.duration(), span.end, |_| Some((2026, 6, 12))).unwrap();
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
        let span = Span { start, end, previous: false };
        let days = chart_parity::day_segments_with(end, span.duration(), end,
            |t| Some((2026, 12, if t < midnight { 10 } else { 11 }))).unwrap();
        let history = vec![vec![Sample { time: midnight - HOUR / 2, remaining: 90. },
                                Sample { time: midnight + HOUR / 2, remaining: 70. }]];
        let daily = daily_usage(&history, span, &days);
        assert_eq!(days[0].end_ms, midnight);
        assert_eq!(daily.iter().map(|d| d.used).collect::<Vec<_>>(), [10., 10.]);
        assert_eq!(daily.iter().map(|d| d.rate).collect::<Vec<_>>(), [20., 20.]);
        assert_eq!(daily[0].observed_end, daily[1].start);
    }

    #[test]
    fn daily_rates_share_scale_without_changing_measured_values() {
        let mut data = RateChart { runs: vec![vec![(0.5, 0.5)]], max_per_hour: 10.,
            recommendation: Some((0.8, 0.4)) };
        data.include_daily_rates(&[DailyUsage { start: 0., observed_end: 0.5,
            used: 10., rate: 20., date: "12-11".into() }]);
        assert_eq!(data.max_per_hour, 20.);
        assert_eq!(data.runs[0][0], (0.5, 0.25));
        assert_eq!(data.recommendation, Some((0.8, 0.2)));
    }
}
