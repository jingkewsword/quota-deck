//! Adapt Rust results to the existing renderer. History and credentials stay
//! on the native side. No chart action performs a provider request.
use quota_app::{Analysis, Dataset, Options};
use quota_deck_forecast::Mode;
use quota_model::history::BreakKind;
use serde_json::{json, Value};

pub fn series(analysis: Vec<Analysis>) -> Vec<Value> {
    analysis
        .into_iter()
        .filter_map(|a| {
            let facts = &a.facts;
            let id = facts.meter.id.as_deref()?;
            let span = facts.span;
            let history = &facts.history;
            let previous = span.previous;
            let balance: Vec<Vec<_>> = history
                .runs
                .iter()
                .map(|run| run.iter().map(|p| (p.time, p.remaining)).collect())
                .collect();
            let mut gaps = vec![];
            let mut resets = vec![];
            for edge in &history.breaks {
                let (a, b) = (edge.from, edge.to);
                match edge.kind {
                    BreakKind::Gap => gaps.push([(a.time, a.remaining), (b.time, b.remaining)]),
                    BreakKind::Reset => {
                        resets.push(json!({"t":b.time, "from":a.remaining, "to":b.remaining}))
                    }
                }
            }
            let daily: Vec<_> = facts
                .daily
                .iter()
                .map(|d| {
                    json!({"start": d.start_ms, "end": d.end_ms,
                "used":d.used,"rate":d.rate,"label":d.date})
                })
                .collect();
            let green = a.green;
            let projection = green.map(|line| {
                let start = span.start + (f64::from(line.from.0) * span.duration() as f64).round() as u64;
                let end = quota_deck_forecast::balance::balance_depletion_time(line,span.start,span.end).unwrap_or(span.end);
                json!({"start":start, "end":end, "remaining":f64::from(line.to.1)*100., "depleted":line.depleted})
            });
            let guide: Vec<_> = a
                .gold
                .iter()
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
                "rate":a.rates.as_ref(), "recommended":a.recommended, "backfill":facts.backfill,
                "lookbackMs":green.map(|line|line.lookback_ms),
                "projection":projection, "forecastRate": green.map(|line| line.rate_per_hour),
                "preliminary":green.is_some_and(|line| line.preliminary),
                "budget":a.gold.as_ref().and_then(|p| p.budget),
                "guide":guide,"creditTarget":a.gold.as_ref().and_then(|p|p.credit_target)
            }))
        })
        .collect()
}

pub fn codex(
    snapshot: &Dataset,
    mode: Mode,
    previous: bool,
    now: u64,
    interval: u64,
    weighted: quota_deck_forecast::WeightedOptions,
    smooth_minutes: u16,
) -> Vec<Value> {
    let mut analysis = snapshot.analyze(
        now,
        Options {
            mode,
            weighted,
            previous,
            smooth_minutes,
            interval_minutes: interval,
        },
    );
    // Electron's flat recommendation is independent of the fitted modes.
    // The UI chooses whether to paint it. Use the natural reset even in coupon view.
    if mode == Mode::Off && !previous {
        for item in &mut analysis {
            let facts = &item.facts;
            item.recommended = facts
                .history
                .runs
                .last()
                .and_then(|run| run.last())
                .filter(|p| p.time <= now)
                .and_then(|p| quota_deck_forecast::recommended(p.remaining, facts.span, now));
        }
    }
    series(analysis)
}

#[cfg(test)]
mod tests {
    use super::*;
    use quota_model::history::WEEK;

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
        let dataset = Dataset::codex(&snapshot);
        let current = codex(
            &dataset,
            Mode::Advanced,
            false,
            now,
            5,
            Default::default(),
            20,
        );
        let chart = &current[0];
        assert_eq!(chart["preliminary"], true);
        let projection = &chart["projection"];
        assert!(projection["start"].as_u64().unwrap().abs_diff(now) < 100);
        assert_eq!(projection["depleted"], false);
        assert!((projection["remaining"].as_f64().unwrap() - 6.).abs() < 0.001);
        assert_eq!(chart["lookbackMs"], 14_400_000);
        assert_eq!(chart["rate"][0][0][1], 3.);
        assert!(!chart["daily"].as_array().unwrap().is_empty());
        assert!(
            chart["guide"].as_array().unwrap().len() > 2,
            "four hours of valid use fit the advanced profile"
        );
        let off = codex(&dataset, Mode::Off, false, now, 5, Default::default(), 20);
        assert_eq!(off[0]["guide"], json!([]));
        assert_eq!(off[0]["recommended"], json!([78. / 24., now]));
        assert!(chart["recommended"].is_null());
        let previous = codex(&dataset, Mode::Off, true, now, 5, Default::default(), 20);
        assert!(previous[0]["recommended"].is_null());
        assert_eq!(off[0]["rate"], chart["rate"]);
        assert_eq!(off[0]["forecastRate"], chart["forecastRate"]);
        let prior = codex(
            &dataset,
            Mode::Adaptive,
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
        let extra = series(
            Dataset::custom(
                &json!({"data":data(48)}),
                snapshot["history"].as_array().unwrap(),
            )
            .analyze(
                now,
                Options {
                    smooth_minutes: 20,
                    ..Default::default()
                },
            ),
        );
        assert_eq!(extra[0]["rate"], chart["rate"]);
        assert!(extra[0]["forecastRate"].is_null());
        assert!(extra[0]["recommended"][0].is_number());
        assert!(extra[0]["guide"].as_array().unwrap().is_empty());
    }
}
