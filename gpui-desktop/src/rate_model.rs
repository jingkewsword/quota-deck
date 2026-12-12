//! Original Electron consumption-rate semantics, independent of GPUI drawing.
use crate::{history_model::{self, Sample, Span}, model::Meter};
use serde_json::Value;

#[cfg(test)]
const HOUR: u64 = 3_600_000;

pub struct RateChart {
    pub runs: Vec<Vec<(f32, f32)>>,
    pub max_per_hour: f64,
    pub recommendation: Option<(f32, f32)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(windows, derive(serde::Deserialize, serde::Serialize))]
pub enum DailyUsageMode {
    #[default]
    #[cfg_attr(windows, serde(rename = "off", alias = "Off"))]
    Off,
    #[cfg_attr(windows, serde(rename = "percent", alias = "Percent"))]
    Percent,
    #[cfg_attr(windows, serde(rename = "rate", alias = "Rate"))]
    Rate,
}

#[cfg(windows)]
impl DailyUsageMode {
    pub const ALL: [(Self, &'static str); 3] = [
        (Self::Off, "关闭"), (Self::Percent, "开启（%）"), (Self::Rate, "开启（% / h）"),
    ];
}

pub use quota_model::rate::DailyUsage;
#[cfg(test)]
use quota_model::rate::daily_usage;
use quota_model::rate::{measured_rates_with_smoothing, DEFAULT_SMOOTH_MINUTES};

impl RateChart {
    /// Step the shared axis up immediately. Shrink only when less than 60%
    /// of it is in use, so small fluctuations don't resize both curves.
    pub fn stabilize(&mut self, gold: &mut [(f32, f32)], prior: Option<f64>, clipped: bool) {
        let maximum = self.max_per_hour;
        let peak = if clipped {
            self.runs.iter().flatten().chain(gold.iter())
                .fold(1.0_f64, |m, p| m.max(f64::from(p.1) * maximum))
        } else { maximum };
        let next = prior.filter(|&old| old >= peak && peak >= old * 0.6).unwrap_or_else(|| {
            let unit = 10f64.powf(peak.log10().floor());
            [1., 1.5, 2., 3., 4., 5., 6., 8., 10.].into_iter()
                .map(|n| (n * unit).ceil()).find(|&n| n >= peak).unwrap_or(peak.ceil())
        });
        if maximum == next { return; }
        let factor = (maximum / next) as f32;
        for p in self.runs.iter_mut().flatten().chain(gold.iter_mut()) { p.1 *= factor; }
        if let Some(p) = &mut self.recommendation { p.1 *= factor; }
        self.max_per_hour = next;
    }

    pub fn include_daily_rates(&mut self, days: &[DailyUsage]) {
        let next = days.iter().fold(self.max_per_hour, |max, day| max.max(day.rate.ceil()));
        let scale = (self.max_per_hour / next) as f32;
        for point in self.runs.iter_mut().flatten() { point.1 *= scale; }
        if let Some((_, y)) = &mut self.recommendation { *y *= scale; }
        self.max_per_hour = next;
    }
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
    chart_runs_smoothed(samples,span,now,show_recommendation,DEFAULT_SMOOTH_MINUTES)
}

pub fn chart_runs_smoothed(samples: &[Vec<Sample>], span: Span, now: u64, show_recommendation: bool, smooth_minutes: u16) -> RateChart {
    let rates = measured_rates_with_smoothing(samples,smooth_minutes);
    let recommendation = samples.last().and_then(|run| run.last()).filter(|_| show_recommendation)
        .and_then(|p| quota_deck_forecast::recommended(p.remaining, span, now));
    from_rates(&rates, span, recommendation)
}

pub fn from_rates(rates: &[Vec<(u64, f64)>], span: Span, recommendation: Option<(f64,u64)>) -> RateChart {
    let start = span.start;
    let period = span.duration();
    let max = rates.iter().flatten().fold(1.0_f64, |m, p| m.max(p.1.ceil()))
        .max(recommendation.map_or(1., |(value, _)| value.ceil()));
    RateChart {
        runs: rates.iter().map(|run| run.iter().map(|&(t, rate)|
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
        data.include_daily_rates(&[DailyUsage { start_ms: 0, end_ms: HOUR, start: 0., observed_end: 0.5,
            used: 10., rate: 20., date: "12-11".into() }]);
        assert_eq!(data.max_per_hour, 20.);
        assert_eq!(data.runs[0][0], (0.5, 0.25));
        assert_eq!(data.recommendation, Some((0.8, 0.2)));
    }
}

impl RateChart {
    /// Overlay only the new gold guide. Keep the underlying native history in
    /// actual %/h by projecting both series through the same vertical scale.
    pub fn with_projection(&mut self, forecast: &crate::forecast::RatePlot) -> Vec<(f32, f32)> {
        if forecast.guide.len() < 2 || !forecast.max.is_finite() || forecast.max < 1. {
            return Vec::new();
        }
        if !forecast.guide.iter().all(|&[x, y]| x.is_finite() && y.is_finite()
            && (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y)) {
            return Vec::new();
        }
        let top = forecast.guide.iter().map(|&[_, y]| y as f64 * forecast.max)
            .fold(0.0_f64, f64::max);
        let maximum = self.max_per_hour.max(top.ceil());
        let rescale = (self.max_per_hour / maximum) as f32;
        for (_, y) in self.runs.iter_mut().flatten() { *y *= rescale; }
        self.max_per_hour = maximum;
        forecast.guide.iter().map(|&[x, y]| (x, (y as f64 * forecast.max / maximum) as f32)).collect()
    }
}

#[cfg(test)]
mod projection_tests {
    use super::*;

    #[test]
    fn shared_axis_resists_jitter_and_preserves_rate_values() {
        let mut chart = RateChart { runs: vec![vec![(0., 1.)]], max_per_hour: 17., recommendation: None };
        let mut gold = [(1., 0.25)];
        chart.stabilize(&mut gold, None, false);
        assert_eq!(chart.max_per_hour, 20.);
        assert!((gold[0].1 * 20. - 4.25).abs() < 1e-5);
        chart.runs[0][0].1 = 0.7;
        chart.stabilize(&mut gold, Some(20.), true);
        assert_eq!(chart.max_per_hour, 20.);
        chart.runs[0][0].1 = 0.2;
        chart.stabilize(&mut gold, Some(20.), true);
        assert_eq!(chart.max_per_hour, 5.);
        assert!((gold[0].1 * 5. - 4.25).abs() < 1e-5);
    }

    #[test]
    fn gold_projection_does_not_replace_native_rates_or_flat_supplier_guide() {
        let mut chart = RateChart {
            runs: vec![vec![(0.2, 0.5), (0.4, 1.0)], vec![(0.6, 0.25)]],
            max_per_hour: 20.,
            recommendation: None,
        };
        use crate::forecast::RatePlot;
        let mut guide = RatePlot {
            id: "secondary_window".into(), reset_at: 100, credit_target: None, budget: None, max: 1000.,
            guide: vec![[0.7, 0.03], [1., 0.]],
            total: 0.,
        };
        let projected = chart.with_projection(&guide);
        assert!(chart.max_per_hour >= 30. && chart.max_per_hour <= 31.);
        assert_eq!(chart.runs.len(), 2);
        for (native, expected) in chart.runs.iter().flatten().zip([10., 20., 5.]) {
            assert!((native.1 as f64 * chart.max_per_hour - expected).abs() < 1e-5);
        }
        assert!((projected[0].1 as f64 * chart.max_per_hour - 30.).abs() < 1e-5);
        guide.guide.clear();
        let old_runs = chart.runs.clone();
        assert!(chart.with_projection(&guide).is_empty());
        assert_eq!(chart.runs, old_runs);
        assert!(chart.recommendation.is_none());
    }
}
