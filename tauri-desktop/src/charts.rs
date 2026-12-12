//! Adapt Rust results to the existing renderer. History and credentials stay
//! on the native side. No chart action performs a provider request.
use chrono::{DateTime, Datelike, Local};
use quota_deck_forecast::{Mode, RatePlot};
use quota_model::{
    balance::balance_forecast,
    calendar::day_segments_with,
    history::{self, BreakKind, Span, WEEK},
    meters, rate,
};
use serde_json::{json, Value};

fn series(
    data: &Value,
    rows: &[Value],
    codex: Option<&Value>,
    previous: bool,
    now: u64,
    interval: u64,
    plots: &[RatePlot],
    smooth_minutes: u16,
) -> Vec<Value> {
    meters(data)
        .filter_map(|meter| {
            let id = meter.id.as_deref()?;
            let span = Span::for_meter(&meter, previous)?;
            if meter.period_ms? > WEEK {
                return None;
            }
            let history = history::series_in(rows, &meter, codex.is_some(), span);
            let balance: Vec<Vec<_>> = history
                .runs
                .iter()
                .map(|run| run.iter().map(|p| (p.time, p.remaining)).collect())
                .collect();
            let mut gaps = vec![];
            let mut resets = vec![];
            for edge in history.breaks {
                let (a, b) = (edge.from, edge.to);
                match edge.kind {
                    BreakKind::Gap => gaps.push([(a.time, a.remaining), (b.time, b.remaining)]),
                    BreakKind::Reset => {
                        resets.push(json!({"t":b.time, "from":a.remaining, "to":b.remaining}))
                    }
                }
            }
            let mut daily = Vec::new();
            if codex.is_some() {
                let days = day_segments_with(span.end, span.duration(), now, |t| {
                    let date =
                        DateTime::from_timestamp_millis(t.try_into().ok()?)?.with_timezone(&Local);
                    Some((
                        date.year().try_into().ok()?,
                        date.month() as u16,
                        date.day() as u16,
                    ))
                })
                .unwrap_or_default();
                for d in rate::daily_usage(&history.runs, span, &days) {
                    if let Some(day) = days.iter().find(|day| day.start == d.start) {
                        daily.push(json!({"start": day.start_ms, "end": day.end_ms,
                        "used":d.used, "rate":d.rate, "label":d.date}));
                    }
                }
            }
            let green = codex
                .filter(|s| {
                    !previous
                        && s["providers"]["codex"]["error"].is_null()
                        && s["providers"]["codex"]["stale"] != true
                })
                .and_then(|s| balance_forecast(s, &meter, now, interval));
            let guide: Vec<_> = plots
                .iter()
                .find(|plot| plot.id == id && plot.reset_at == span.end)
                .into_iter()
                .flat_map(|plot| {
                    plot.guide.iter().map(move |[x, y]| {
                        let t =
                            span.start + (f64::from(*x) * span.duration() as f64).round() as u64;
                        (t, f64::from(*y) * plot.max)
                    })
                })
                .collect();
            Some(json!({
                "id":id, "start":span.start, "end":span.end, "lastWeek":previous,
                "balance":balance, "gaps":gaps, "resets":resets, "daily":daily,
                "rate":rate::measured_rates_with_smoothing(&history.runs,smooth_minutes),
                "lookbackMs":green.map(|line|line.lookback_ms),
                "forecastRate": green.map(|line| line.rate_per_hour),
                "preliminary":green.is_some_and(|line| line.preliminary),
                "guide":guide
            }))
        })
        .collect()
}

pub fn codex(
    snapshot: &Value,
    mode: Mode,
    previous: bool,
    now: u64,
    interval: u64,
    weighted: quota_deck_forecast::WeightedOptions,
    smooth_minutes: u16,
) -> Vec<Value> {
    let rows = snapshot["history"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let provider = &snapshot["providers"]["codex"];
    let plots = if previous || mode == Mode::Off || !provider["error"].is_null() {
        Vec::new()
    } else {
        quota_deck_forecast::calculate_with_options(snapshot, mode, now, weighted)
            .unwrap_or_default()
    };
    if provider["data"]["windows"].is_array() {
        return series(
            &provider["data"],
            rows,
            Some(snapshot),
            previous,
            now,
            interval,
            &plots,
            smooth_minutes,
        );
    }
    // History-only records omit the display label. Never reuse an old live snapshot.
    let Some(row) = rows.iter().rev().find(|r| r["provider"] == "codex") else {
        return vec![];
    };
    let mut data = row["data"].clone();
    if let Some(windows) = data["windows"].as_array_mut() {
        for w in windows {
            w["label"] = json!("Codex");
        }
    }
    series(
        &data,
        rows,
        Some(snapshot),
        previous,
        now,
        interval,
        &[],
        smooth_minutes,
    )
}

pub fn supplier(data: &Value, rows: &[Value], now: u64, smooth_minutes: u16) -> Vec<Value> {
    series(data, rows, None, false, now, 0, &[], smooth_minutes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_rates_daily_usage_and_guides_are_independent() {
        let now = 1_800_000_000_000u64;
        let data = |i: u64| {
            json!({"windows":[{"id":"secondary_window","label":"Week",
            "periodMs":WEEK,"resetAt":now+86_400_000,"usedPercent":10.+i as f64/4.}]})
        };
        let history: Vec<_> = (0..=48)
            .map(|i| {
                json!({"provider":"codex",
            "timestampMs":now-(48-i)*300_000,"sampleIntervalMs":300_000,"data":data(i)})
            })
            .collect();
        let snapshot =
            json!({"providers":{"codex":{"dataAt":now,"data":data(48)}},"history":history});
        let current = codex(
            &snapshot,
            Mode::Simple,
            false,
            now,
            5,
            Default::default(),
            20,
        );
        let chart = &current[0];
        assert_eq!(chart["preliminary"], true);
        assert_eq!(chart["lookbackMs"], 14_400_000);
        assert_eq!(chart["rate"][0][0][1], 3.);
        assert!(!chart["daily"].as_array().unwrap().is_empty());
        assert!(chart["guide"].as_array().unwrap().len() >= 2);
        let off = codex(&snapshot, Mode::Off, false, now, 5, Default::default(), 20);
        assert_eq!(off[0]["guide"], json!([]));
        assert_eq!(off[0]["rate"], chart["rate"]);
        assert_eq!(off[0]["forecastRate"], chart["forecastRate"]);
        let prior = codex(
            &snapshot,
            Mode::Complex,
            true,
            now,
            5,
            Default::default(),
            20,
        );
        assert_eq!(prior[0]["lastWeek"], true);
        assert_eq!(prior[0]["balance"], json!([]));
        assert!(prior[0]["forecastRate"].is_null());
        assert_eq!(prior[0]["guide"], json!([]));
        let extra = supplier(&data(48), snapshot["history"].as_array().unwrap(), now, 20);
        assert_eq!(extra[0]["rate"], chart["rate"]);
        assert!(extra[0]["forecastRate"].is_null());
    }
}
