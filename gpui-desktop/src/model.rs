use serde_json::{Value, json};

pub use quota_model::Meter;

/// Keep one in-memory sample per refresh when either supplier chart is enabled.
pub fn record_supplier_sample(history: &mut std::collections::HashMap<String, Vec<Value>>, meta: &Value, provider: &Value, refresh_minutes: u64) {
    if meta["display"]["balance"] != true && meta["display"]["rate"] != true { return; }
    let (Some(id), Some(t), Some(windows)) = (
        meta["id"].as_str(), provider["dataAt"].as_u64(), provider["data"]["windows"].as_array(),
    ) else { return };
    let rows = history.entry(id.to_owned()).or_default();
    rows.push(json!({"timestampMs":t,"sampleIntervalMs":refresh_minutes * 60_000,"data":{"windows":windows}}));
    if rows.len() > 2016 { rows.remove(0); }
}


pub struct PlotBreak {
    pub from: (f32, f32),
    pub to: (f32, f32),
    pub kind: crate::history_model::BreakKind,
}

pub struct BalanceChart {
    pub runs: Vec<Vec<(f32, f32)>>,
    pub breaks: Vec<PlotBreak>,
}

/// A display-only starting estimate; historical cycles supply a slope, never samples.
pub fn inferred_start(snapshot: &Value, meter: &Meter, first: (f32, f32)) -> Option<(f32, f32)> {
    if first.1 >= 1. || first.0 < 0. { return None; }
    if first.0 <= 0.1 { return Some((0., 1.)); }
    let (end, period, id) = (meter.reset_at?, meter.period_ms?, meter.id.as_deref()?);
    let start = end.checked_sub(period)?;
    let first_time = start + (first.0 as f64 * period as f64) as u64;
    let Some(rows) = snapshot["history"].as_array() else { return Some((0., 1.)) };
    let mut samples: Vec<_> = rows.iter().filter_map(|row| {
        if row["provider"] != "codex" { return None; }
        let time = row["timestampMs"].as_u64()?;
        let window = row["data"]["windows"].as_array()?.iter().find(|w|
            w["id"] == id && w["periodMs"].as_u64() == Some(period))?;
        let reset = window["resetAt"].as_u64()?;
        if time < reset.saturating_sub(period.saturating_add(1_000)) || time > reset.saturating_add(1_000) { return None; }
        let used = window["usedPercent"].as_f64().filter(|n| (0. ..=100.).contains(n))?;
        let interval = row["sampleIntervalMs"].as_u64().unwrap_or(300_000);
        Some((time, used, reset, interval))
    }).collect();
    samples.sort_by_key(|s| s.0);
    let slope = samples.windows(2).filter_map(|pair| {
        let (a, b) = (pair[0], pair[1]);
        let dt = b.0.checked_sub(a.0)?;
        if dt == 0 || dt > b.3.saturating_add(b.3 / 2) || a.2.abs_diff(b.2) > 1_000 || b.1 <= a.1 { return None; }
        Some((a.0.abs_diff(first_time).min(b.0.abs_diff(first_time)), (b.1 - a.1) / 100. * period as f64 / dt as f64))
    }).min_by_key(|(distance, _)| *distance).map(|(_, slope)| slope).unwrap_or(0.);
    if !slope.is_finite() || slope <= 0. { return Some((0., 1.)); }
    Some((((first.0 as f64 - (1. - first.1 as f64) / slope).max(0.)) as f32, 1.))
}

pub fn meters(data: &Value) -> impl Iterator<Item = Meter> + '_ {
    data["windows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|w| {
            Some(Meter {
                label: w["label"].as_str()?.into(),
                remaining: 100. - w["usedPercent"].as_f64()?.clamp(0., 100.),
                reset_at: w["resetAt"].as_u64(),
                id: w["id"].as_str().map(str::to_owned),
                period_ms: w["periodMs"].as_u64(),
            })
        })
}

pub fn balance_runs(snapshot: &Value, meter: &Meter) -> Vec<Vec<(f32, f32)>> {
    balance_chart(snapshot, meter).runs
}

pub fn balance_chart(snapshot: &Value, meter: &Meter) -> BalanceChart {
    balance_chart_in(snapshot, meter, crate::history_model::Span::for_meter(meter, false))
}

pub fn balance_chart_in(snapshot: &Value, meter: &Meter, span: Option<crate::history_model::Span>) -> BalanceChart {
    let Some(span) = span else { return BalanceChart { runs: Vec::new(), breaks: Vec::new() } };
    let rows = snapshot["history"].as_array().map(Vec::as_slice).unwrap_or_default();
    let history = crate::history_model::series_in(rows, meter, true, span);
    let point = |sample: crate::history_model::Sample| (span.x(sample.time), (sample.remaining / 100.) as f32);
    BalanceChart {
        runs: history.runs.into_iter().map(|run| run.into_iter().map(point).collect()).collect(),
        breaks: history.breaks.into_iter().map(|gap| PlotBreak {
            from: point(gap.from), to: point(gap.to), kind: gap.kind,
        }).collect(),
    }
}

pub fn balance_history(rows: &[Value], meter: &Meter) -> Vec<Vec<(f32, f32)>> {
    normalized_balance(rows, meter, false)
}

fn normalized_balance(rows: &[Value], meter: &Meter, codex_only: bool) -> Vec<Vec<(f32, f32)>> {
    let (Some(end), Some(period)) = (meter.reset_at, meter.period_ms) else { return Vec::new() };
    let Some(start) = end.checked_sub(period).filter(|_| period > 0) else { return Vec::new() };
    crate::history_model::runs(rows, meter, codex_only).into_iter().map(|run| {
        run.into_iter().map(|sample| (
            ((sample.time - start) as f64 / period as f64) as f32,
            (sample.remaining / 100.) as f32,
        )).collect()
    }).collect()
}

// The normal entry point never fills the widget or history with a fixture.
#[cfg(any(windows, test))]
pub fn startup_snapshot(smoke: bool, now: u64) -> Value {
    if smoke {
        return demo(now);
    }
    json!({"providers": {}, "history": []})
}

pub fn demo(now: u64) -> Value {
    const HOUR: u64 = 3_600_000;
    let end = now + 24 * 3_600_000;
    let codex = |used: f64, week: f64| {
        quota_deck_core::parse_codex(&json!({
        "plan_type": "plus", "rate_limit": {
            "primary_window":{"used_percent":used,"limit_window_seconds":18000,"reset_at":(now+3_600_000)/1000},
            "secondary_window":{"used_percent":week,"limit_window_seconds":604800,"reset_at":end/1000}
        }, "rate_limit_reset_credits":{"available_count":2}
    })).expect("valid demonstration data")
    };
    let glm = quota_deck_core::parse_glm(&json!({"success":true,"data":{"level":"pro","limits":[
        {"type":"TOKENS_LIMIT","percentage":38,"nextResetTime":now+3_600_000},
        {"type":"TIME_LIMIT","usage":60,"currentValue":14,"remaining":46}
    ]}}))
    .expect("valid demonstration data");
    let history: Vec<_> = (0..=60)
        .filter(|i| !(24..31).contains(i))
        .map(|i| {
            json!({
                "provider":"codex","timestampMs":now-(60-i)*HOUR,"sampleIntervalMs":HOUR,
                "data":codex(29., 11. + i as f64 * 0.75)
            })
        })
        .collect();
    json!({"providers":{"codex":{"data":codex(29.,56.)},"glm":{"data":glm}},"history":history})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn supplier_rate_only_collects_one_sample_and_plots_measured_rate() {
        let reset = 18_000_000u64;
        let meter = Meter { label: "Quota".into(), remaining: 80., reset_at: Some(reset),
            id: Some("primary".into()), period_ms: Some(reset) };
        let mut history = std::collections::HashMap::new();
        let mut meta = json!({"id":"example","display":{"balance":false,"rate":true}});
        for i in 0..10u64 {
            let provider = json!({"dataAt":3_600_000+i*300_000,"data":{"windows":[{
                "id":"primary","periodMs":reset,"resetAt":reset,"usedPercent":i*2}]}});
            record_supplier_sample(&mut history, &meta, &provider, 5);
        }
        assert_eq!(meta["display"]["balance"], false);
        let rows = &history["example"];
        assert_eq!(rows.len(), 10);
        assert!(!crate::rate_model::chart_rows(rows, &meter, 6_300_000, false, false).unwrap().runs.is_empty());
        meta["display"]["balance"] = json!(true);
        let provider = json!({"dataAt":6_600_000,"data":{"windows":[{"id":"primary"}]}});
        record_supplier_sample(&mut history, &meta, &provider, 5);
        assert_eq!(history["example"].len(), 11);
        meta["display"] = json!({"balance":false,"rate":false});
        record_supplier_sample(&mut history, &meta, &provider, 5);
        assert_eq!(history["example"].len(), 11);
    }
    #[test]
    fn starting_estimate_falls_back_to_period_start_when_slope_is_missing() {
        let meter = Meter { label: "5h".into(), remaining: 53., reset_at: Some(18_000_000),
            id: Some("primary".into()), period_ms: Some(18_000_000) };
        assert_eq!(inferred_start(&json!({"history": []}), &meter, (0.5, 0.53)), Some((0., 1.)));
        assert_eq!(inferred_start(&json!({"history": []}), &meter, (0., 0.53)), Some((0., 1.)));
        assert_eq!(inferred_start(&json!({"history": []}), &meter, (0.5, 1.)), None);
    }
    #[test]
    fn supplier_charts_use_only_the_rows_supplied_for_that_provider() {
        let reset = 1_800_000_000_000u64;
        let meter = Meter {
            label: "Quota".into(),
            remaining: 80.,
            reset_at: Some(reset),
            id: Some("primary".into()),
            period_ms: Some(18_000_000),
        };
        let rows = |used: f64| {
            vec![
                json!({"timestampMs":reset-300_000,"sampleIntervalMs":300_000,
            "data":{"windows":[{"id":"primary","periodMs":18_000_000,"usedPercent":used}]}}),
            ]
        };
        assert_eq!(balance_history(&rows(20.), &meter)[0][0].1, 0.8);
        assert_eq!(balance_history(&rows(50.), &meter)[0][0].1, 0.5);
        assert!(balance_history(&[], &meter).is_empty());
    }

    #[test]
    fn ordinary_start_does_not_seed_example_usage_or_history() {
        let empty = startup_snapshot(false, 1_800_000_000_000);
        assert!(empty["providers"].as_object().unwrap().is_empty());
        assert!(empty["history"].as_array().unwrap().is_empty());
        let smoke = startup_snapshot(true, 1_800_000_000_000);
        assert!(!smoke["history"].as_array().unwrap().is_empty());
    }

    #[test]
    fn fixture_uses_the_shared_rust_parsers() {
        let d = demo(1_800_000_000_000);
        let m: Vec<_> = meters(&d["providers"]["codex"]["data"]).collect();
        assert_eq!(m.len(), 2);
        assert_eq!(m[1].remaining, 44.);
        assert_eq!(d["providers"]["glm"]["data"]["others"][0]["current"], 14.);
        assert_eq!(balance_runs(&d, &m[1]).len(), 2);
    }
}
