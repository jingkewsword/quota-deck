use chrono::Local;
use quota_deck_forecast::{Mode, RatePlot, WeightedOptions, balance, calculate_observed};
use quota_model::{
    Meter,
    history::WEEK,
    observation::{LiveQuota, Observation, Observations, Source},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const HOUR: u64 = 3_600_000;
const MODES: [Mode; 3] = [Mode::Daily, Mode::Advanced, Mode::Adaptive];

#[derive(Default)]
struct Difference {
    count: usize,
    sum: f64,
    absolute: f64,
}

impl Difference {
    fn add(&mut self, delta: f64) {
        self.count += 1;
        self.sum += delta;
        self.absolute += delta.abs();
    }

    fn mean(&self, sum: f64) -> Option<f64> {
        (self.count > 0).then(|| sum / self.count as f64)
    }
}

#[derive(Default)]
struct Scores {
    origins: usize,
    matched: usize,
    balance: Difference,
    unchanged: f64,
    guides: [Difference; 3],
    credit_targets: usize,
    beyond_credit_target: usize,
}

impl Scores {
    fn report(&self, id: &str, period: u64, horizon: u64) -> Value {
        let mut guidance = json!({});
        for (mode, d) in MODES.into_iter().zip(&self.guides) {
            guidance[mode.key()] = json!({
                "n": d.count, "meanActualMinusBudgetPp":d.mean(d.sum),
                "meanAbsoluteGapPp":d.mean(d.absolute)
            });
        }
        guidance[Mode::Adaptive.key()]["creditTargets"] = json!(self.credit_targets);
        guidance[Mode::Adaptive.key()]["beyondCreditTarget"] = json!(self.beyond_credit_target);
        let b = &self.balance;
        json!({
            "window":id, "periodHours":period/HOUR, "horizonHours":horizon/HOUR,
            "origins":self.origins, "matched":self.matched,
            "balance":{"n":b.count, "maePp":b.mean(b.absolute),
                "biasPp":b.mean(b.sum), "unchangedMaePp":b.mean(self.unchanged)},
            "guidance":guidance
        })
    }
}

// The plot stores normalized time and rate. Integrate its piecewise linear
// curve only to the observation being scored, including the last partial edge.
fn budget(plot: &RatePlot, period: u64, until: u64) -> Option<f64> {
    // The chart's f32 x coordinate can round the exact endpoint in either direction.
    let deadline = plot.credit_target.unwrap_or(plot.reset_at);
    if until > deadline || plot.guide.len() < 2 {
        return None;
    }
    if until == deadline {
        return Some(plot.total);
    }
    let x = (until - (plot.reset_at - period)) as f64 / period as f64;
    let mut area = 0.;
    for edge in plot.guide.windows(2) {
        let [a, left] = edge[0].map(f64::from);
        let [b, right] = edge[1].map(f64::from);
        if b <= a || x <= a {
            continue;
        }
        let width = x.min(b) - a;
        let end = left + (right - left) * width / (b - a);
        area += width * (left + end) / 2.;
        if b >= x {
            return Some(area * plot.max * period as f64 / HOUR as f64);
        }
    }
    None
}

struct Prediction {
    rate: Option<f64>,
    guides: [Option<RatePlot>; 3],
}

// This boundary has no access to the holdout, including its timestamp.
fn predict(rows: &[Value], p: &Observation) -> Option<Prediction> {
    let meter = Meter {
        label: String::new(),
        remaining: 100. - p.used,
        reset_at: Some(p.reset),
        period_ms: Some(p.period),
        id: Some(p.id.clone()),
    };
    // A timestamp may contain separate rows for different windows. Use only the
    // row that supplied this origin, including its then-available credit dates.
    let mut live = rows
        .iter()
        .rev()
        .take_while(|r| r["timestampMs"].as_u64() == Some(p.time))
        .filter(|r| r["provider"] == "codex")
        .map(LiveQuota::parse)
        .find(|q| {
            q.windows
                .iter()
                .any(|w| w.id == p.id && w.period == p.period && w.reset == p.reset)
        })?;
    live.at = Some(p.time);
    live.windows.retain(|w| w.id == p.id);
    let past = Observations::parse(rows, Source::Codex, &[]);
    let rate = balance::forecast_from(&past, &meter, p.time, p.interval.div_ceil(60_000))
        .map(|f| f.rate_per_hour);
    let guides = MODES.map(|mode| {
        calculate_observed(
            &past,
            &live,
            mode,
            p.time,
            &Local,
            WeightedOptions::default(),
        )?
        .pop()
    });
    Some(Prediction { rate, guides })
}

fn target<'a>(tail: &[&'a Observation], p: &Observation, horizon: u64) -> Option<&'a Observation> {
    let mut previous = p;
    for &q in tail {
        if q.time >= p.reset
            || q.reset != p.reset
            || q.period != p.period
            || q.plan != p.plan
            || q.used < previous.used
        {
            return None;
        }
        if q.time >= p.time + horizon {
            return (q.time - p.time - horizon <= p.interval.min(300_000)).then_some(q);
        }
        previous = q;
    }
    None
}

// Both the scoped reader and the demo supply rows in timestamp order.
pub fn evaluate(rows: &[Value]) -> Vec<Value> {
    let observations = Observations::parse(rows, Source::Codex, &[]);
    let mut reports = Vec::new();
    for id in ["primary_window", "secondary_window"] {
        let mut samples: Vec<_> = observations.iter().filter(|p| p.id == id).collect();
        samples.dedup_by(|later, earlier| {
            if later.time != earlier.time {
                return false;
            }
            *earlier = *later;
            true
        });
        let mut groups = BTreeMap::<u64, Scores>::new();
        let mut last = None;
        for (i, &p) in samples.iter().enumerate() {
            let horizon = match p.period {
                WEEK => 6 * HOUR,
                n if n == 5 * HOUR => HOUR,
                _ => continue,
            };
            if p.time >= p.reset || p.reset < p.period || p.time < p.reset - p.period {
                continue;
            }
            let scores = groups.entry(p.period).or_default();
            if p.used >= 100.
                || p.time + horizon >= p.reset
                || last.is_some_and(|(reset, period, next)| {
                    reset == p.reset && period == p.period && p.time < next
                })
            {
                continue;
            }
            last = Some((p.reset, p.period, p.time + HOUR));
            scores.origins += 1;
            let Some(q) = target(&samples[i + 1..], p, horizon) else {
                continue;
            };
            scores.matched += 1;
            let end = rows.partition_point(|r| r["timestampMs"].as_u64() <= Some(p.time));
            let Some(prediction) = predict(&rows[..end], p) else {
                continue;
            };
            let used = q.used - p.used;
            if let Some(rate) = prediction.rate {
                let elapsed = (q.time - p.time) as f64 / HOUR as f64;
                let remaining = (100. - p.used - rate * elapsed).max(0.);
                scores.balance.add(remaining - (100. - q.used));
                scores.unchanged += used;
            }
            for (d, plot) in scores.guides.iter_mut().zip(prediction.guides) {
                let Some(plot) = plot else { continue };
                if let Some(deadline) = plot.credit_target {
                    scores.credit_targets += 1;
                    if q.time > deadline {
                        scores.beyond_credit_target += 1;
                        continue;
                    }
                }
                if let Some(amount) = budget(&plot, p.period, q.time) {
                    d.add(used - amount);
                }
            }
        }
        for (period, scores) in groups {
            reports.push(scores.report(id, period, if period == WEEK { 6 * HOUR } else { HOUR }));
        }
    }
    reports
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weekly_replay_uses_only_credit_dates_known_at_the_origin() {
        let start = 1_800_000_000_000_u64;
        let mut rows: Vec<_> = (0_u64..=6)
            .map(|i| {
                json!({
                    "provider":"codex", "timestampMs":start+i*HOUR, "sampleIntervalMs":HOUR,
                    "data":{"windows":[{"id":"secondary_window", "periodMs":WEEK,
                        "resetAt":start+WEEK, "usedPercent":20+i}]}
                })
            })
            .collect();
        let credit = |hours: u64| json!([start + hours * HOUR]);
        rows[1]["data"]["credits"] = json!(1);
        rows[1]["data"]["creditExpiries"] = credit(3);
        // An unrelated window at the same instant must not replace the weekly origin.
        rows.insert(
            1,
            json!({
                "provider":"codex", "timestampMs":start, "sampleIntervalMs":HOUR,
                "data":{"windows":[{"id":"primary_window", "periodMs":5*HOUR,
                    "resetAt":start+5*HOUR, "usedPercent":100}]}
            }),
        );
        let weekly = |rows: &[Value]| {
            evaluate(rows)
                .into_iter()
                .find(|report| report["window"] == "secondary_window")
                .unwrap()
        };
        let natural = weekly(&rows);
        let adaptive = &natural["guidance"]["adaptive"];
        assert_eq!(adaptive["n"], 1);
        assert_eq!(adaptive["creditTargets"], 0);

        rows[0]["data"]["credits"] = json!(1);
        rows[0]["data"]["creditExpiries"] = credit(6);
        let exact = weekly(&rows);
        let adaptive = &exact["guidance"]["adaptive"];
        assert_eq!(adaptive["creditTargets"], 1);
        assert_eq!(adaptive["n"], 1);
        // Six points spent out of an 80-point budget at the exact deadline.
        assert!((adaptive["meanActualMinusBudgetPp"].as_f64().unwrap() + 74.).abs() < 1e-6);

        rows[0]["data"]["creditExpiries"] = credit(5);
        let late = weekly(&rows);
        assert_eq!(late["guidance"]["adaptive"]["beyondCreditTarget"], 1);
        assert_eq!(late["guidance"]["adaptive"]["n"], 0);
        for mode in ["daily", "advanced"] {
            assert_eq!(late["guidance"][mode], natural["guidance"][mode]);
        }
    }

    #[test]
    fn rate_change_is_unseen_until_next_origin() {
        let results = evaluate(&crate::demo());
        let report = &results[0];
        assert_eq!(report["matched"], 4);
        // The past hour predicts 12, 12, 24. Observed use is 12, 24, 24.
        assert_eq!(
            report["balance"],
            json!({
                "n":3, "biasPp":4.0, "maePp":4.0, "unchangedMaePp":20.0
            })
        );
        for mode in MODES {
            assert_eq!(report["guidance"][mode.key()]["n"], 4);
        }
    }

    #[test]
    fn missing_label_or_intervening_refill_is_not_zero_error() {
        let mut rows = crate::demo();
        rows.truncate(27);
        rows[18]["data"]["windows"][0]["usedPercent"] = json!(0);
        rows.drain(12..14);
        let reports = evaluate(&rows);
        assert_eq!(reports[0]["origins"], 3);
        assert_eq!(reports[0]["matched"], 0);
        assert!(reports[0]["balance"]["maePp"].is_null());
    }

    #[test]
    fn partial_edge_integrates_in_percentage_points() {
        let plot = RatePlot {
            id: String::new(),
            max: 10.,
            reset_at: 4 * HOUR,
            credit_target: None,
            budget: None,
            guide: vec![[0.5, 0.], [1., 1.]],
            total: 10.,
        };
        assert_eq!(budget(&plot, 4 * HOUR, 3 * HOUR), Some(2.5));
    }
}
