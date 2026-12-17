//! Synthetic holdouts have known outcomes even when the input is sparse.
use super::*;
use chrono::Utc;

const START: u64 = 30 * WEEK;
const STEP: u64 = HOUR / 4;
const N: usize = 168 * 4;

fn row(time: u64, reset: u64, interval: u64, used: f64) -> Value {
    json!({"provider":"codex", "timestampMs":time, "sampleIntervalMs":interval,
        "data":{"windows":[{"id":"secondary_window", "periodMs":WEEK,
            "resetAt":reset, "usedPercent":used}]}})
}

#[derive(Default)]
struct Errors {
    day: Difference,
    week: Difference,
    false_positive: usize,
    missed: usize,
    eta: Difference,
}

impl Errors {
    fn report(&self) -> Value {
        let mae = |d: &Difference| d.mean(d.absolute);
        json!({"next24hMaePp":mae(&self.day), "toResetMaePp":mae(&self.week),
            "falsePositive":self.false_positive, "missed":self.missed, "etaMaeHours":mae(&self.eta)})
    }
}

#[derive(Default)]
struct Comparison {
    origins: usize,
    exhausted: usize,
    missing: [usize; 2],
    deferred: [usize; 2],
    errors: [Errors; 2],
}

impl Comparison {
    fn score(&mut self, rates: [Option<f64>; 2], left: f64, future: &[f64]) {
        let truth = future
            .iter()
            .position(|&u| u >= 100.)
            .map(|i| i as f64 / 4.);
        self.origins += 1;
        self.exhausted += usize::from(truth.is_some());
        for (i, rate) in rates.iter().enumerate() {
            if rate.is_none() {
                self.missing[i] += 1;
                self.deferred[i] += usize::from(truth.is_some());
            }
        }
        let [Some(model), Some(baseline)] = rates else {
            return;
        };
        let hours = (future.len() - 1) as f64 / 4.;
        let eta = [model, baseline].map(|r| (r > 0. && r * hours >= left).then(|| left / r));
        for (i, rate) in [model, baseline].into_iter().enumerate() {
            let errors = &mut self.errors[i];
            if hours >= 24. {
                errors
                    .day
                    .add((rate * 24.).min(left) - (future[96] - future[0]));
            }
            errors
                .week
                .add((rate * hours).min(left) - (future.last().unwrap() - future[0]));
            errors.false_positive += usize::from(eta[i].is_some() && truth.is_none());
            errors.missed += usize::from(eta[i].is_none() && truth.is_some());
            if let ([Some(a), Some(b)], Some(t)) = (eta, truth) {
                errors.eta.add([a, b][i] - t);
            }
        }
    }

    fn report(&self) -> Value {
        let stats = |i: usize| {
            json!({"missing":self.missing[i],
            "missingWhenExhausted":self.deferred[i], "paired":self.errors[i].report()})
        };
        let e = &self.errors[0];
        json!({"origins":self.origins, "exhausted":self.exhausted, "paired":e.week.count,
            "fullDayPairs":e.day.count, "etaPairs":e.eta.count,
            "balance":stats(0), "cycleMean":stats(1)})
    }
}

// Keep the live origin and cycle start anchored while older reset times oscillate.
fn sampled(used: &[f64], mask: &str, rounded: bool) -> Vec<Value> {
    let at = used.len() - 1;
    used.iter()
        .enumerate()
        .filter_map(|(i, &u)| {
            let skip = match mask {
                "every12h" => i % 48 != 0,
                "dayOnly" => !(7..23).contains(&(i / 4 % 24)),
                "last48hMissing" => at - i < 192,
                "gap" => (8..14).contains(&i),
                _ => false,
            };
            if skip && i != at {
                return None;
            }
            let drift = if mask == "jitter" && i != at && i != 0 {
                if i % 2 == 0 { 3000 } else { -3000 }
            } else {
                0
            };
            Some(row(
                START + i as u64 * STEP,
                (START + WEEK).checked_add_signed(drift).unwrap(),
                STEP,
                if rounded { u.floor() } else { u },
            ))
        })
        .collect()
}

fn holdouts() -> Value {
    let mut scores = BTreeMap::<_, Comparison>::new();
    for pattern in 0..5 {
        let mut used = [0.0_f64; N + 1];
        // Accumulate in fortieths so rounding at exact percentage boundaries is stable.
        let mut units = 0;
        for (i, total) in used[1..].iter_mut().enumerate() {
            let h = i / 4;
            units += match pattern {
                0 => 5,
                1 => 8,
                2 if (8..20).contains(&(h % 24)) => 10,
                2 => 0,
                3 if (48..96).contains(&h) => 0,
                3 => 9,
                _ if h < 96 => 3,
                _ => 13,
            };
            *total = f64::from(units.min(4000)) / 40.;
        }
        for at in (0..N).step_by(24).take_while(|&i| used[i] < 100.) {
            for mask in ["dense", "every12h", "dayOnly", "last48hMissing", "jitter"] {
                let rows = sampled(&used[..=at], mask, true);
                let past = Observations::parse(&rows, Source::Codex, &[]);
                let p = past.iter().next_back().unwrap();
                let first = past.iter().next().unwrap();
                let mean = (p.time > first.time)
                    .then(|| (p.used - first.used) * HOUR as f64 / (p.time - first.time) as f64);
                let model = balance_rate(&past, p);
                scores
                    .entry(mask)
                    .or_default()
                    .score([model, mean], 100. - p.used, &used[at..]);
            }
        }
    }
    scores
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.report()))
        .collect()
}

fn adaptive(rows: &[Value]) -> RatePlot {
    let past = Observations::parse(rows, Source::Codex, &[]);
    let now = past.iter().next_back().unwrap().time;
    let mut live = LiveQuota::parse(rows.last().unwrap());
    live.at = Some(now);
    calculate_observed(&past, &live, Mode::Adaptive, now, &Utc, Default::default())
        .unwrap()
        .remove(0)
}

// Inspect the displayed allocation without assuming any particular fit is best.
fn stability() -> Value {
    let mut probes = json!({});
    for kind in ["habit", "changed", "nightRest", "nightGap", "holiday"] {
        let mut rows = vec![];
        for week in 0..8 {
            let start = START + week * WEEK;
            let mut used = 0.;
            for h in 0..168 {
                let hour = h % 24;
                if kind != "nightGap" || hour >= 8 {
                    rows.push(row(start + h * HOUR, start + WEEK, HOUR, used));
                }
                let rest = if hour < 8 { 0. } else { 0.6 };
                used += match kind {
                    "changed" if week == 7 && h >= 96 => rest,
                    "nightGap" | "nightRest" => rest,
                    "holiday" if week == 7 && h < 24 => 0.,
                    "habit" | "holiday" => match h / 24 {
                        0 => 0.9,
                        1 => 0.3,
                        2..=3 => 0.1,
                        _ => 0.4,
                    },
                    _ => 0.4,
                };
            }
        }
        let now = START + 8 * WEEK;
        rows.push(row(now, now + WEEK, HOUR, 0.));
        let hourly = |history: &[Value]| {
            let plot = adaptive(history);
            let spend = |h| budget(&plot, WEEK, now + h * HOUR).unwrap();
            json!([4u64, 12, 36, 60, 76, 148].map(|h| spend(h + 1) - spend(h)))
        };
        probes[kind] = hourly(&rows);
        if kind == "holiday" {
            probes["lastTwoWeeks"] = hourly(&rows[6 * 168..]);
        }
    }
    probes["urgent"] = json!([8, 4, 1].map(|hours: u64| {
        let plot = adaptive(&[row(START, START + hours * HOUR, HOUR, 60.)]);
        let rates = |i: usize| f64::from(plot.guide[i][1]) * plot.max;
        [
            rates(0),
            rates(plot.guide.len() / 2),
            rates(plot.guide.len() - 1),
        ]
    }));
    let uniform: Vec<_> = (0..=96).map(|i| i as f64 / 2.).collect();
    for mask in ["dense", "gap", "jitter"] {
        let mut values = vec![];
        for at in [15, 17, 31, 33, 47, 49, 96] {
            let rows = sampled(&uniform[..=at], mask, false);
            let plot = adaptive(&rows);
            values.push(json!({"elapsedHours":at as f64/4.,
                "next6hPp":budget(&plot,WEEK,START+at as u64*STEP+6*HOUR),
                "durationHours":plot.budget.map(|b|b.duration_ms as f64/HOUR as f64)}));
        }
        probes[mask] = json!(values);
    }
    probes
}

pub(crate) fn report() -> Value {
    json!({"source":"synthetic", "balanceHoldouts":holdouts(), "adaptiveGuidance":stability()})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_rates_are_not_negative_calls_and_only_pairs_count() {
        let mut s = Comparison::default();
        let truth = [90., 95., 100.];
        s.score([None, Some(20.)], 10., &truth);
        s.score([Some(20.), None], 10., &truth);
        s.score([Some(0.), Some(20.)], 10., &truth);
        s.score([Some(40.), Some(20.)], 10., &truth);
        s.score([Some(40.), Some(0.)], 10., &[90., 90.]);
        let r = s.report();
        assert_eq!(r["paired"], 3);
        assert_eq!(r["etaPairs"], 1);
        for key in ["balance", "cycleMean"] {
            assert_eq!(r[key]["missingWhenExhausted"], 1);
            assert!(r[key]["paired"]["next24hMaePp"].is_null());
        }
        assert_eq!(r["balance"]["paired"]["etaMaeHours"], 0.25);
        assert_eq!(r["balance"]["paired"]["falsePositive"], 1);
        assert_eq!(r["balance"]["paired"]["missed"], 1);
        assert_eq!(r["cycleMean"]["paired"]["toResetMaePp"], 0.);
    }

    #[test]
    fn early_end_spends_the_budget_and_does_not_extend_credit() {
        let rows: Vec<_> = (0..=24)
            .map(|h| row(START + h * HOUR, START + WEEK, HOUR, h as f64 * 2.))
            .collect();
        let mut plot = adaptive(&rows);
        let end = plot.budget.unwrap().depletion_at.unwrap();
        let past = Observations::parse(&rows, Source::Codex, &[]);
        let p = past.iter().next_back().unwrap();
        let mut audit = Budgets::default();
        audit.record(p, Some(&plot));
        assert_eq!(audit.report()["goals"]["earlyReset"]["invalid"], 0);
        assert_eq!(budget(&plot, WEEK, end + HOUR), Some(plot.total));
        plot.credit_target = Some(end + HOUR);
        assert_eq!(budget(&plot, WEEK, end + HOUR + 1), None);
        plot.credit_target = Some(end - 1);
        audit.record(p, Some(&plot));
        assert_eq!(audit.report()["goals"]["earlyCredit"]["invalid"], 1);
    }
}
