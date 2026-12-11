//! Original Electron consumption-rate semantics, independent of GPUI drawing.
use crate::model::Meter;
use serde_json::Value;

const HOUR: u64 = 3_600_000;
const HALF_HOUR: u64 = HOUR / 2;
const TEN_MINUTES: u64 = 600_000;

pub struct RateChart {
    pub runs: Vec<Vec<(f32, f32)>>,
    pub max_per_hour: f64,
    pub recommendation: Option<(f32, f32)>,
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
    let end = meter.reset_at?;
    let period = meter.period_ms.filter(|p| *p > 0)?;
    let start = end.checked_sub(period)?;
    let runs: Vec<Vec<(u64, f64)>> = crate::history_model::runs(rows, meter, codex_only)
        .into_iter().map(|run| run.into_iter().map(|sample| (sample.time, sample.remaining)).collect()).collect();
    let rates: Vec<_> = runs.iter().filter_map(|run| {
        let valid = run.get(1..).unwrap_or_default();
        let result = hourly_rates(valid);
        (!result.is_empty()).then_some(result)
    }).collect();
    let recommendation = runs.last().and_then(|run| run.last()).and_then(|p| {
        (show_recommendation && (start..end).contains(&now))
            .then(|| (p.1.max(0.) * HOUR as f64 / (end - now) as f64, now))
    });
    let max = rates.iter().flatten().fold(1.0_f64, |m, p| m.max(p.1.ceil()))
        .max(recommendation.map_or(1., |(value, _)| value.ceil()));
    Some(RateChart {
        runs: rates.into_iter().map(|run| run.into_iter().map(|(t, rate)|
            (((t - start) as f64 / period as f64) as f32, (rate / max) as f32)).collect()).collect(),
        max_per_hour: max,
        recommendation: recommendation.map(|(rate, time)|
            (((time - start) as f64 / period as f64) as f32, (rate / max) as f32)),
    })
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
    fn gold_projection_does_not_replace_native_rates_or_flat_supplier_guide() {
        let mut chart = RateChart {
            runs: vec![vec![(0.2, 0.5), (0.4, 1.0)], vec![(0.6, 0.25)]],
            max_per_hour: 20.,
            recommendation: None,
        };
        use crate::forecast::RatePlot;
        let mut guide = RatePlot {
            id: "secondary_window".into(), reset_at: 100, max: 1000.,
            rates: vec![vec![[0.75, 0.8]]], guide: vec![[0.7, 0.03], [1., 0.]],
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
