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

pub struct DailyUsage {
    pub start: f32,
    pub observed_end: f32,
    pub used: f64,
    pub rate: f64,
}

/// Allocate only observed, continuous consumption to local calendar days.
pub fn daily_usage(rows: &[Value], meter: &Meter, now: u64) -> Vec<DailyUsage> {
    let (Some(end), Some(period)) = (meter.reset_at, meter.period_ms) else { return Vec::new() };
    let Some(start) = end.checked_sub(period).filter(|_| period > 0) else { return Vec::new() };
    let days = crate::chart_parity::day_segments(end, period, now);
    let runs = crate::history_model::runs(rows, meter, true);
    days.into_iter().filter_map(|day| {
        let day_start = start + (day.start as f64 * period as f64) as u64;
        let day_end = start + (day.end as f64 * period as f64) as u64;
        let mut used = 0.;
        let mut observed = 0u64;
        let mut observed_end = day_start;
        for run in &runs {
            for pair in run.windows(2) {
                let from = pair[0].time.max(day_start);
                let to = pair[1].time.min(day_end);
                if to <= from || pair[1].time <= pair[0].time { continue; }
                used += (pair[0].remaining - pair[1].remaining) * (to - from) as f64 / (pair[1].time - pair[0].time) as f64;
                observed += to - from;
                observed_end = observed_end.max(to);
            }
        }
        (observed > 0).then(|| DailyUsage { start: day.start,
            observed_end: ((observed_end - start) as f64 / period as f64) as f32,
            used, rate: used * HOUR as f64 / observed as f64 })
    }).collect()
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
