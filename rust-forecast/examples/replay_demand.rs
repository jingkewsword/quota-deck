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
struct Scores {
    origins: usize,
    scored: usize,
    day: f64,
    full_day: usize,
    week: f64,
    fp: usize,
    missed: usize,
    matched_eta: usize,
    eta: f64,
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
                let rows: Vec<_> = (0..=at)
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
                    .map(row)
                    .collect();
                let now = START + at as u64 * STEP;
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
                    continue;
                };
                let left = 100. - actual[at].floor();
                let next = (at + 24 * 12).min(N);
                summary.scored += 1;
                let predict = |i: usize| {
                    e.consumption(&Utc, now, START + i as u64 * STEP)
                        .unwrap()
                        .min(left)
                };
                if at + 24 * 12 <= N {
                    summary.full_day += 1;
                    summary.day += (predict(next) - (actual[next] - actual[at])).abs();
                }
                summary.week += (predict(N) - (actual[N] - actual[at])).abs();
                let truth = actual[at..]
                    .iter()
                    .position(|&a| a >= 100.)
                    .map(|i| now + i as u64 * STEP);
                let predicted = e.expected_depletion_at(&Utc, now, START + WEEK, left);
                match (predicted, truth) {
                    (Some(a), Some(b)) => {
                        summary.matched_eta += 1;
                        summary.eta += a.abs_diff(b) as f64 / HOUR as f64;
                    }
                    (None, Some(_)) => summary.missed += 1,
                    (Some(_), None) => summary.fp += 1,
                    (None, None) => {}
                }
            }
        }
    }
    for (mask, s) in masks.into_iter().zip(scores) {
        println!(
            "{mask}: {}/{} estimates, MAE next24h {:.2}, to-reset {:.2}, FP {}, FN {}, ETA MAE {:.2}h (n={})",
            s.scored,
            s.origins,
            s.day / s.full_day as f64,
            s.week / s.scored as f64,
            s.fp,
            s.missed,
            s.eta / s.matched_eta as f64,
            s.matched_eta
        );
    }
}
