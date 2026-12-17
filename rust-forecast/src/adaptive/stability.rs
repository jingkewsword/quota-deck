use super::*;
use crate::{Mode, Observations, calculate_with_state};
use chrono::Utc;
use serde_json::json;

const NOW: i64 = 2 * WEEK;
const WIN: Window = Window {
    id: "secondary_window",
    reset: NOW + 48 * HOUR,
    period: WEEK,
};
fn sample(t: i64, left: f64) -> Sample<'static> {
    Sample {
        window: WIN,
        t,
        remaining: left,
        interval: HOUR / 12,
        plan: None,
        capped: false,
        credit_deadline: None,
        credits: None,
        boundary: false,
    }
}

#[test]
fn only_the_near_guide_responds_to_a_confirmed_restart() {
    // Equal rates in every historical five-minute slot, equal gaps, spend
    // and live balance. Only splitting the last poll confirms a restart.
    let draw = |left: i64, split: bool, coupon: Option<i64>| {
        let row = |ago, interval, remaining: f64| {
            json!({"provider":"codex","timestampMs":NOW-ago,"sampleIntervalMs":interval,
                "data":{"credits":1,"creditExpiries":[coupon],"windows":[{
                    "id":WIN.id,"periodMs":WEEK,"resetAt":WIN.reset,"usedPercent":100.-remaining}]}})
        };
        let mut rows: Vec<_> = (1..=25)
            .rev()
            .map(|i| row(i * HOUR, HOUR, (left + i) as f64 + 0.5))
            .collect();
        rows.push(row(BIN, HOUR / 12, left as f64 + 1.5));
        if split {
            rows.push(row(2 * HOUR / 12, HOUR / 12, left as f64 + 1.));
            rows.push(row(HOUR / 12, HOUR / 12, left as f64 + 0.5));
        }
        rows.push(row(0, if split { HOUR / 12 } else { BIN }, left as f64));
        let input = Observations::parse(&rows, quota_model::observation::Source::Codex, &[]);
        let mut live = LiveQuota::parse(rows.last().unwrap());
        live.at = Some(NOW as u64);
        calculate_with_state(
            &input,
            &live,
            Mode::Adaptive,
            NOW as u64,
            &Utc,
            Default::default(),
            &mut None,
        )
        .unwrap()
        .remove(0)
    };
    for (left, coupon, early) in [
        (15, None, true),
        (60, None, false),
        (30, Some(NOW + 13 * HOUR + BIN / 2), false),
        (60, Some(NOW + 13 * HOUR), false),
        (60, Some(NOW + HOUR / 2), false),
    ] {
        let [single, confirmed] = [false, true].map(|split| draw(left, split, coupon));
        let (a, b) = (single.budget.unwrap(), confirmed.budget.unwrap());
        assert_eq!(a.evidence, b.evidence);
        assert_eq!(a.depletion_at.is_some(), early);
        assert_eq!(a.depletion_at, b.depletion_at);
        assert_eq!(a.duration_ms, b.duration_ms);
        assert_eq!(single.credit_target, coupon.map(|v| v as u64));
        let decode = |p: &crate::RatePlot| {
            p.guide
                .iter()
                .map(|&[x, y]| {
                    (
                        (WIN.start() - NOW) as f64 + f64::from(x) * WEEK as f64,
                        f64::from(y) * p.max,
                    )
                })
                .collect::<Vec<_>>()
        };
        let (slow, fast) = (decode(&single), decode(&confirmed));
        assert_eq!(slow.len(), fast.len());
        for p in [&single, &confirmed] {
            assert!((p.total - left as f64).abs() < 1e-7);
        }
        if a.duration_ms < HOUR as u64 {
            assert_eq!(slow, fast);
            continue;
        }
        // Spending 1.5 points in 15 minutes is slower than the 60-point
        // coupon allocation but faster than the other long-run guides.
        assert!((fast[0].1 - 6.).abs() < (slow[0].1 - 6.).abs());
        assert_eq!(area(&fast[..3]) > area(&slow[..3]), slow[0].1 < 6.);
        for (&(t, v), &(u, w)) in slow.iter().zip(&fast) {
            assert_eq!(t, u);
            assert!(w.is_finite() && w >= 0.);
            if t >= 6. * HOUR as f64 {
                assert!((v - w).abs() < 1e-5);
            }
        }
        assert!((area(&fast) - area(&slow)).abs() < 1e-4);
    }
}

#[test]
fn sustained_activity_can_still_bring_depletion_forward() {
    let draw = |busy_hours: i64| {
        let rows: Vec<_> = (0..=48 * 12)
            .rev()
            .map(|i| {
                let busy = i.min(busy_hours * 12);
                let used = (busy as f64 * 1.5 + (i - busy) as f64 * 0.25) / 12.;
                sample(NOW - i * HOUR / 12, 20. + used)
            })
            .collect();
        let curve = guide(
            &Utc,
            &rows,
            WIN,
            NOW,
            WIN.reset,
            20.,
            Default::default(),
            false,
        );
        assert!((area(&curve) - 20.).abs() < 1e-7);
        curve.last().unwrap().0 as i64
    };
    assert_eq!(draw(1), WIN.reset);
    assert!(draw(24) < WIN.reset - 8 * HOUR);
}

#[test]
fn no_local_spend_or_short_horizon_leaves_the_guide_alone() {
    for mut curve in [
        vec![(0., 1.), (BIN as f64, 1.), (HOUR as f64, 1.)],
        vec![
            (0., 1.),
            (BIN as f64, 1.),
            (HOUR as f64, 0.),
            ((6 * HOUR) as f64, 0.),
        ],
    ] {
        let before = curve.clone();
        apply_weekly_pace(&mut curve, 20., 0.8);
        assert_eq!(curve, before);
    }
}

#[test]
fn missing_flat_polls_change_neither_demand_nor_trust() {
    let run = |idle: i64, continuous: bool| {
        let mut rows: Vec<_> = (0..=288)
            .rev()
            .map(|i| sample(NOW - idle - i * HOUR / 12, 15. + i as f64 / 12.))
            .collect();
        if continuous {
            let mut t = NOW - idle + HOUR / 12;
            while t < NOW {
                rows.push(sample(t, 15.));
                t += HOUR / 12;
            }
        }
        rows.push(sample(NOW, 15.));
        rows
    };
    let forecast = |r: &[Sample]| {
        let (curve, e) = project(&Utc, r, WIN, NOW, WIN.reset, 15., Default::default(), false);
        assert!((area(&curve) - 15.).abs() < 1e-7);
        (
            e.unwrap(),
            (curve.last().unwrap().0 as i64 - NOW) as f64 / HOUR as f64,
        )
    };
    let mut last = None;
    for idle in [
        16 * 60_000,
        10 * HOUR + 35 * 60_000,
        DAY - 60_000,
        DAY + 60_000,
        2 * DAY,
        3 * DAY,
    ] {
        let mut rows = run(idle, false);
        let (e, end) = forecast(&rows);
        let (dense, dense_end) = forecast(&run(idle, true));
        assert_eq!(e, dense);
        assert!(e.confidence > 0.);
        if idle == DAY + 60_000 {
            let (before, hours): (f64, f64) = last.unwrap();
            assert!((before - e.confidence).abs() < 0.002 && (hours - end).abs() < 0.1);
        }
        last = Some((e.confidence, end));
        let before = weighted::collect(&Utc, &rows, WIN, NOW, Default::default(), true).unwrap();
        assert_eq!(before.all.observed, DAY);
        assert_eq!(before.recent_rate, None);
        assert!(weekly_evidence(&rows[..rows.len() - 1], WIN, NOW, 1.5).is_none());
        for i in 1..=6 {
            rows.push(sample(NOW + i * HOUR / 12, 15. - i as f64 / 6.));
        }
        let awake =
            weighted::collect(&Utc, &rows, WIN, NOW + HOUR / 2, Default::default(), true).unwrap();
        assert!((awake.recent_rate.unwrap() - 2.).abs() < 1e-8);
        let (after, ev) = project(
            &Utc,
            &rows,
            WIN,
            NOW + HOUR / 2,
            WIN.reset,
            14.,
            Default::default(),
            false,
        );
        eprintln!(
            "idle {}m trust {:.5}, end {:.4}h (dense {:.4}h), awake {:.5} end {:.4}h",
            idle / 60000,
            e.confidence,
            end,
            dense_end,
            ev.unwrap().confidence,
            (after.last().unwrap().0 - NOW as f64) / HOUR as f64
        );
    }
}

#[test]
fn only_repeated_overlapping_breaks_change_rhythm() {
    let test = |n: i64, delta: f64, shift: i64, active: bool| {
        let mut rows = vec![];
        if active {
            for i in 0..=12 {
                rows.push(sample(
                    NOW - 5 * DAY + 3 * HOUR + i * HOUR / 12,
                    90. - i as f64 / 12.,
                ));
            }
        }
        for d in (1..=n).rev() {
            let t = NOW - (d + 1) * DAY - HOUR + if d == 1 { shift } else { 0 };
            let left = 35. + 15. * d as f64;
            rows.extend([sample(t, left), sample(t + 8 * HOUR, left - delta)]);
        }
        rows.extend(
            (0..=288)
                .rev()
                .map(|i| sample(NOW - i * HOUR / 12, 60. + i as f64 / 12.)),
        );
        let (curve, e) = project(
            &Utc,
            &rows,
            WIN,
            NOW,
            WIN.reset,
            60.,
            Default::default(),
            false,
        );
        assert_eq!(e.unwrap().confidence, 1.);
        assert!((area(&curve) - 60.).abs() < 1e-6);
        curve[12].1 / curve[60].1
    };
    let ratios = [0, 1, 2, 3].map(|n| test(n, 0., 0, false));
    let opposing = test(3, 0., 0, true);
    eprintln!("03:00/15:00 {ratios:?}, measured activity {opposing}");
    assert_eq!(ratios[0], ratios[1]);
    assert!(ratios[1] > ratios[2] && ratios[2] > ratios[3]);
    assert!(ratios[1] - ratios[2] > ratios[2] - ratios[3]);
    assert!(opposing > ratios[3]);
    assert!(test(3, 1., 0, false) > ratios[3] && test(3, 1., 0, false) < ratios[0]);
    assert!(test(3, 9., 0, false) >= ratios[0]);
    assert_eq!(test(2, 0., 10 * HOUR, false), ratios[0]);
}

#[test]
fn calibration_forecasts_before_scoring_each_non_overlapping_interval() {
    let mut rows: Vec<_> = (0..=8)
        .map(|h| sample(NOW + (h - 8) * HOUR, 80. - h as f64 * 2.5))
        .collect();
    for p in &mut rows {
        p.interval = HOUR;
    }
    let prior = weekly_evidence(&rows, WIN, NOW, 1.5).unwrap();
    assert_eq!(prior.rate * 4., 10.);
    let end = NOW + 4 * HOUR;
    let mut confidence = vec![];
    for actual in [0., 9., 10., 11., 20.] {
        let mut full = rows.clone();
        for h in 1..=4 {
            let mut p = sample(NOW + h * HOUR, 60. - actual * h as f64 / 4.);
            p.interval = HOUR;
            full.push(p);
        }
        let dense = weekly_evidence(&full, WIN, end, 1.5).unwrap();
        assert_eq!(weekly_evidence(&full, WIN, NOW, 1.5), Some(prior));
        full.drain(rows.len()..rows.len() + 3);
        assert_eq!(weekly_evidence(&full, WIN, end, 1.5), Some(dense));
        eprintln!(
            "expected 10 actual {actual} rate {:.4} trust {:.5}",
            dense.rate, dense.confidence
        );
        confidence.push(dense.confidence);
    }
    assert_eq!(confidence[0], prior.confidence);
    assert!(
        confidence[2] > confidence[1]
            && confidence[2] > confidence[3]
            && confidence[3] > confidence[4]
    );
    for i in 1..=2 {
        rows.push(sample(NOW + i * BLOCK, 60. - 20. * i as f64));
    }
    assert!(
        weekly_evidence(&rows, WIN, NOW + 2 * BLOCK, 1.5)
            .unwrap()
            .rate
            > 40. / 12.
    );
}

#[test]
fn advanced_keeps_its_reset_tolerance_in_both_windows() {
    let draw = |offset: Option<i64>| {
        let rows: Vec<_> = (0..=36)
            .filter(|&i| i != 18 || offset.is_some())
            .map(|i| {
                let drift = if i == 18 { offset.unwrap() } else { 0 };
                let meter = |id: &str, period: i64, reset: i64| {
                    json!({"id":id, "periodMs":period, "resetAt":reset+drift,
                           "usedPercent":i*i/36})
                };
                json!({"provider":"codex", "timestampMs":NOW-(36-i)*HOUR/12,
                "sampleIntervalMs":HOUR/12, "data":{"windows":[
                    meter(WIN.id, WEEK, WIN.reset),
                    meter("primary_window", 5*HOUR, NOW+HOUR)
                ]}})
            })
            .collect();
        let live = json!({"dataAt":NOW,"data":rows.last().unwrap()["data"]});
        let snapshot = json!({"providers":{"codex":live},"history":rows});
        crate::calculate_in(&snapshot, Mode::Advanced, NOW as u64, &Utc).unwrap()
    };

    // Dropping the middle poll creates a gap wider than the sampling limit.
    // A 2 s offset must reject those same two pairs, even inside the weekly 3 s tolerance.
    let [full, edge, drift, gap] = [Some(0), Some(1000), Some(2000), None].map(draw);
    assert_eq!(full.len(), 2);
    for i in 0..2 {
        assert_ne!(full[i].guide, gap[i].guide);
        assert!(full[i].budget.is_none() && full[i].credit_target.is_none());
        assert_eq!(full[i].guide.last().unwrap()[0], 1.);
    }
    assert_eq!(json!(edge), json!(full));
    assert_eq!(json!(drift), json!(gap));
}

#[test]
fn anchor_and_boundaries_survive_the_public_path() {
    let row = |ago: i64, offset: i64, used: i64| {
        json!({"provider":"codex","timestampMs":NOW-ago*HOUR,"sampleIntervalMs":HOUR,
        "data":{"planType":"plus","credits":1,"windows":[{"id":WIN.id,"periodMs":WEEK,"resetAt":WIN.reset+offset,"usedPercent":used}]}})
    };
    let clean: Vec<_> = (0..=24).rev().map(|i| row(i, 0, 61 - i)).collect();
    let draw = |rows: &[_], left: i64, drift: i64, early: &mut _| {
        let input = Observations::parse(rows, quota_model::observation::Source::Codex, &[]);
        let mut live = LiveQuota::parse(&row(0, drift, 100 - left));
        live.at = Some(NOW as u64);
        let p = calculate_with_state(
            &input,
            &live,
            Mode::Adaptive,
            NOW as u64,
            &Utc,
            Default::default(),
            early,
        )
        .unwrap()
        .remove(0);
        assert_eq!(p.reset_at, (WIN.reset + drift) as u64);
        p.budget.unwrap()
    };
    let mut state = None;
    let end = |left, drift, early: &mut _| {
        let v: Vec<_> = (0..=24)
            .rev()
            .map(|i| row(i, drift, 100 - left - i))
            .collect();
        draw(&v, left, drift, early).depletion_at
    };
    assert_eq!(end(40, 0, &mut state), None);
    assert!(end(39, 0, &mut state).is_some());
    assert!(end(42, 0, &mut state).is_some());
    assert!(end(41, 2000, &mut state).is_some());
    assert_eq!(end(41, 4000, &mut state), None);
    let mut jitter = clean.clone();
    jitter[22] = row(2, 2000, 59);
    jitter[20] = row(4, 1000, 57);
    jitter.push(row(-1, 0, 0));
    let baseline = draw(&clean, 39, 0, &mut None);
    assert_eq!(
        draw(&jitter, 39, 0, &mut None).depletion_at,
        baseline.depletion_at
    );
    for change in ["deadline", "plan", "credit", "cap", "refill", "period"] {
        let mut r = clean.clone();
        let d = &mut r[22]["data"];
        match change {
            "deadline" => d["windows"][0]["resetAt"] = json!(WIN.reset + 3001),
            "plan" => d["planType"] = json!("other"),
            "credit" => d["credits"] = json!(2),
            "cap" => d["shortCapped"] = json!(true),
            "refill" => d["windows"][0]["usedPercent"] = json!(10),
            _ => {
                d["windows"][0]["periodMs"] = json!(5 * HOUR);
                d["windows"][0]["resetAt"] = json!(NOW + HOUR);
            }
        }
        assert!(draw(&r, 39, 0, &mut None).evidence.is_none(), "{change}");
    }
}

#[test]
fn raw_demand_replay_keeps_sparse_totals_and_ignores_guidance_targets() {
    // The held-out 24 hours consume up to 16 points at a steady one point/hour.
    // Delete observations, not consumption, from the history.
    let dense: Vec<_> = (0..=72 * 12)
        .map(|i| sample(NOW - (72 * 12 - i) * HOUR / 12, 88. - i as f64 / 12.))
        .collect();
    let sparse: Vec<_> = dense.iter().step_by(12 * 12).copied().collect();
    let mut jitter = sparse.clone();
    for (i, row) in jitter.iter_mut().enumerate() {
        row.window.reset += if i == 6 {
            0
        } else if i % 2 == 0 {
            -3000
        } else {
            3000
        };
    }
    let actual_in_24h = 16.;
    let actual_to_reset = 16.;
    let actual_depletion = (NOW + 16 * HOUR) as u64;
    for rows in [&dense, &sparse, &jitter] {
        let rows = crate::weekly::scope(rows, WIN, None);
        let mut expected = None;
        for end in [WIN.reset, NOW + 8 * HOUR, NOW + HOUR / 4] {
            let (_, evidence) = project(&Utc, &rows, WIN, NOW, end, 16., Default::default(), false);
            let e = evidence.unwrap();
            let forecast = |until| {
                e.consumption(&Utc, NOW as u64, until as u64)
                    .unwrap()
                    .min(16.)
            };
            assert!((forecast(NOW + DAY) - actual_in_24h).abs() < 1e-8);
            assert!((forecast(WIN.reset) - actual_to_reset).abs() < 1e-8);
            assert!(e.rate > 0.);
            let eta = e
                .expected_depletion_at(&Utc, NOW as u64, WIN.reset as u64, 16.)
                .unwrap();
            assert!(eta.abs_diff(actual_depletion) <= 1);
            assert_eq!(
                e.expected_depletion_at(&Utc, NOW as u64, WIN.reset as u64, 55.),
                None
            );
            assert!(
                (e.consumption(&Utc, NOW as u64, (NOW + DAY) as u64).unwrap() - 24.).abs() < 1e-8
            );
            assert!(expected.is_none_or(|prior| prior == e));
            expected = Some(e);
        }
    }
}

#[test]
fn fixed_week_anchor_keeps_continuous_pairs_with_opposite_offsets() {
    let mut clean: Vec<_> = (0..=24 * 12)
        .map(|i| sample(NOW - (24 * 12 - i) * HOUR / 12, 73. - (i / 12) as f64))
        .collect();
    let baseline = weekly_evidence(&clean, WIN, NOW, 1.5).unwrap();
    for (i, row) in clean.iter_mut().enumerate().take(24 * 12) {
        row.window.reset += if i % 2 == 0 { -3000 } else { 3000 };
    }
    let scoped = crate::weekly::scope(&clean, WIN, None);
    assert_eq!(weekly_evidence(&scoped, WIN, NOW, 1.5), Some(baseline));

    // Outside the same anchor is still outside, even if close to its neighbor.
    clean[24 * 12 - 2].window.reset = WIN.reset + 3001;
    let scoped = crate::weekly::scope(&clean, WIN, None);
    assert_eq!(scoped.len(), 2);
    assert!(weekly_evidence(&scoped, WIN, NOW, 1.5).is_none());
}

#[test]
fn week_deadline_uses_the_current_side_of_the_profile() {
    let end = WIN.reset;
    let now = end - 12 * HOUR;
    let rate = |t: f64| if t < end as f64 { 1. } else { 500. };
    let points = sample_profile(now, end, true, rate);
    assert_eq!(points.last(), Some(&(end as f64, 1.)));
    assert!((area(&points) - 12.).abs() < 1e-9);

    // A real fifteen-minute deadline still permits the intended high
    // recommendation. The endpoint rule targets membership, not peak height.
    let urgent = guide(
        &Utc,
        &[],
        WIN,
        end - BIN,
        end,
        55.,
        Default::default(),
        false,
    );
    assert_eq!(urgent.last().unwrap().0, end as f64);
    assert!((area(&urgent) - 55.).abs() < 1e-9);
    assert!(urgent.iter().map(|p| p.1).fold(0., f64::max) > 220.);
}
