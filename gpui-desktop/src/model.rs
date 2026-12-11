use serde_json::{Value, json};

#[derive(Debug, PartialEq)]
pub struct Meter {
    pub label: String,
    pub remaining: f64,
    pub reset_at: Option<u64>,
    pub id: Option<String>,
    pub period_ms: Option<u64>,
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
    let rows = snapshot["history"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let (Some(end), Some(period)) = (meter.reset_at, meter.period_ms) else {
        return BalanceChart { runs: Vec::new(), breaks: Vec::new() };
    };
    let Some(start) = end.checked_sub(period).filter(|_| period > 0) else {
        return BalanceChart { runs: Vec::new(), breaks: Vec::new() };
    };
    let history = crate::history_model::series(rows, meter, true);
    let point = |sample: crate::history_model::Sample| (
        ((sample.time - start) as f64 / period as f64) as f32,
        (sample.remaining / 100.) as f32,
    );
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
        quota_deck_rust::parse_codex(&json!({
        "plan_type": "plus", "rate_limit": {
            "primary_window":{"used_percent":used,"limit_window_seconds":18000,"reset_at":(now+3_600_000)/1000},
            "secondary_window":{"used_percent":week,"limit_window_seconds":604800,"reset_at":end/1000}
        }, "rate_limit_reset_credits":{"available_count":2}
    })).expect("valid demonstration data")
    };
    let glm = quota_deck_rust::parse_glm(&json!({"success":true,"data":{"level":"pro","limits":[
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
