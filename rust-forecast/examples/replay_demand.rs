//! Compare demand estimates with held-out consumption, not with the guidance line.
use chrono::Utc;
use quota_deck_forecast::{Mode, calculate_observed};
use quota_model::observation::{LiveQuota, Observations, Source};
use serde_json::json;

const HOUR: u64 = 3_600_000;
const WEEK: u64 = 168 * HOUR;
const STEP: u64 = HOUR / 12;
const N: usize = 168 * 12;
const START: u64 = 30 * WEEK;

#[derive(Default)]
struct Verdicts {
    fp: usize,
    missed: usize,
}

impl Verdicts {
    fn record(&mut self, prediction: Option<u64>, truth: Option<u64>) {
        match (prediction, truth) {
            (None, Some(_)) => self.missed += 1,
            (Some(_), None) => self.fp += 1,
            _ => {}
        }
    }
}

#[derive(Default)]
struct Scores {
    origins: usize,
    scored: usize,
    common: usize,
    baseline_scored: usize,
    no_estimate_exhausted: usize,
    no_estimate_not_exhausted: usize,
    baseline_no_estimate_exhausted: usize,
    baseline_no_estimate_not_exhausted: usize,
    full_day: usize,
    day: [f64; 2],
    week: [f64; 2],
    model: Verdicts,
    model_common: Verdicts,
    baseline_common: Verdicts,
    baseline_all: Verdicts,
    matched_eta: usize,
    eta: [f64; 2],
}

fn mean(total: f64, count: usize) -> String {
    if count == 0 {
        "n/a".into()
    } else {
        format!("{:.2}", total / count as f64)
    }
}

fn main() {
    let jitter = !std::env::args().any(|arg| arg == "--no-jitter");
    let masks = ["dense", "12h", "night", "recent48h", "recent96h"];
    let mut scores: [Scores; 5] = Default::default();
    for seed in 0..30 {
        let mut actual = vec![0f64; N + 1];
        for i in 1..=N {
            let hour = (i - 1) / 12 % 24;
            let day = (i - 1) / 288;
            let h = (hour + seed % 5) % 24;
            let a = if (8..12).contains(&h) || (15..20).contains(&h) {
                0.9
            } else {
                0.05
            };
            let rate = match seed % 5 {
                0 => 0.40 + (seed % 7) as f64 * 0.07,
                1 => a,
                2 => a * if day >= 5 { 0.4 } else { 1.4 },
                3 => {
                    if day == 3 || day == 4 {
                        0.
                    } else {
                        a * 1.6
                    }
                }
                _ => a * if day < 4 { 0.5 } else { 2.4 },
            };
            let noise = if seed % 5 == 0 {
                1.
            } else {
                0.8 + ((i * 31 + seed * 11) % 17) as f64 / 40.
            };
            actual[i] = (actual[i - 1] + rate * noise / 12.).min(100.);
        }
        for at in (48 * 12..N).step_by(3 * 12) {
            if actual[at] >= 100. {
                break;
            }
            let now = START + at as u64 * STEP;
            let left = 100. - actual[at].floor();
            let next = (at + 24 * 12).min(N);
            let truth = actual[at..]
                .iter()
                .position(|&a| a >= 100.)
                .map(|i| now + i as u64 * STEP);
            for (m, summary) in scores.iter_mut().enumerate() {
                summary.origins += 1;
                let row = |i: usize| {
                    let drift = if !jitter || i == at {
                        0_i64
                    } else if (i + i / 144) % 2 == 0 {
                        -3000
                    } else {
                        3000
                    };
                    json!({"provider":"codex","timestampMs":START+i as u64*STEP,"sampleIntervalMs":STEP,
                    "data":{"planType":"plus","windows":[{"id":"secondary_window","periodMs":WEEK,
                    "resetAt":(START+WEEK).checked_add_signed(drift).unwrap(),"usedPercent":actual[i].floor()}]}})
                };
                let sampled: Vec<_> = (0..=at)
                    .filter(|&i| {
                        i == at
                            || match m {
                                0 => true,
                                1 => i % (12 * 12) == 0,
                                2 => (7..23).contains(&(i / 12 % 24)),
                                3 => i <= at - 48 * 12,
                                _ => at.checked_sub(96 * 12).is_some_and(|x| i <= x),
                            }
                    })
                    .collect();
                let rows: Vec<_> = sampled.iter().copied().map(row).collect();
                // Use only observed (rounded) endpoints in this synthetic cycle.
                let first = sampled[0];
                let baseline_rate = (at > first).then(|| {
                    (actual[at].floor() - actual[first].floor())
                        / ((at - first) as f64 * STEP as f64 / HOUR as f64)
                });
                let baseline_eta = |rate: f64| {
                    if rate == 0. {
                        return None;
                    }
                    let eta_ms = (left / rate * HOUR as f64).ceil();
                    (eta_ms <= (START + WEEK - now) as f64).then(|| now + eta_ms as u64)
                };
                if let Some(rate) = baseline_rate {
                    summary.baseline_scored += 1;
                    summary.baseline_all.record(baseline_eta(rate), truth);
                } else if truth.is_some() {
                    summary.baseline_no_estimate_exhausted += 1;
                } else {
                    summary.baseline_no_estimate_not_exhausted += 1;
                }
                let mut live = LiveQuota::parse(rows.last().unwrap());
                live.at = Some(now);
                let input = Observations::parse(&rows, Source::Codex, &[]);
                let plot = calculate_observed(
                    &input,
                    &live,
                    Mode::Adaptive,
                    now,
                    &Utc,
                    Default::default(),
                )
                .unwrap();
                let Some(e) = plot[0].budget.and_then(|b| b.evidence) else {
                    if truth.is_some() {
                        summary.no_estimate_exhausted += 1;
                    } else {
                        summary.no_estimate_not_exhausted += 1;
                    }
                    continue;
                };
                summary.scored += 1;
                let model_eta = e.expected_depletion_at(&Utc, now, START + WEEK, left);
                summary.model.record(model_eta, truth);
                let Some(rate) = baseline_rate else {
                    continue;
                };
                summary.common += 1;
                let baseline_predict =
                    |i: usize| (rate * (i - at) as f64 * STEP as f64 / HOUR as f64).min(left);
                let predict = |i: usize| {
                    e.consumption(&Utc, now, START + i as u64 * STEP)
                        .unwrap()
                        .min(left)
                };
                if at + 24 * 12 <= N {
                    summary.full_day += 1;
                    let actual_day = actual[next] - actual[at];
                    summary.day[0] += (predict(next) - actual_day).abs();
                    summary.day[1] += (baseline_predict(next) - actual_day).abs();
                }
                let actual_week = actual[N] - actual[at];
                summary.week[0] += (predict(N) - actual_week).abs();
                summary.week[1] += (baseline_predict(N) - actual_week).abs();
                let baseline_eta = baseline_eta(rate);
                summary.model_common.record(model_eta, truth);
                summary.baseline_common.record(baseline_eta, truth);
                if let (Some(model), Some(baseline), Some(actual)) =
                    (model_eta, baseline_eta, truth)
                {
                    summary.matched_eta += 1;
                    summary.eta[0] += model.abs_diff(actual) as f64 / HOUR as f64;
                    summary.eta[1] += baseline.abs_diff(actual) as f64 / HOUR as f64;
                }
            }
        }
    }
    for (mask, s) in masks.into_iter().zip(scores) {
        assert_eq!(
            s.scored + s.no_estimate_exhausted + s.no_estimate_not_exhausted,
            s.origins
        );
        assert_eq!(
            s.baseline_scored
                + s.baseline_no_estimate_exhausted
                + s.baseline_no_estimate_not_exhausted,
            s.origins
        );
        println!(
            "{mask}: model {}/{} estimates, baseline {}/{}; no estimate truth (model / baseline): exhausted {} / {}, not exhausted {} / {}",
            s.scored,
            s.origins,
            s.baseline_scored,
            s.origins,
            s.no_estimate_exhausted,
            s.baseline_no_estimate_exhausted,
            s.no_estimate_not_exhausted,
            s.baseline_no_estimate_not_exhausted,
        );
        println!(
            "  common origins (model / same-cycle mean): next24h MAE {} / {} pp (n={}), to-reset MAE {} / {} pp (n={})",
            mean(s.day[0], s.full_day),
            mean(s.day[1], s.full_day),
            s.full_day,
            mean(s.week[0], s.common),
            mean(s.week[1], s.common),
            s.common
        );
        println!(
            "  common origins: FP {} / {}, FN {} / {}, ETA MAE {} / {} h (n={}, both called true exhaustion)",
            s.model_common.fp,
            s.baseline_common.fp,
            s.model_common.missed,
            s.baseline_common.missed,
            mean(s.eta[0], s.matched_eta),
            mean(s.eta[1], s.matched_eta),
            s.matched_eta
        );
        println!(
            "  where available: baseline FP {}, FN {}; model FP {}, FN {}; all origins: missed or deferred true exhaustions (model / baseline) {} / {}",
            s.baseline_all.fp,
            s.baseline_all.missed,
            s.model.fp,
            s.model.missed,
            s.model.missed + s.no_estimate_exhausted,
            s.baseline_all.missed + s.baseline_no_estimate_exhausted,
        );
    }
}
