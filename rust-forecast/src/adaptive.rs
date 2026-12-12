//! Guidance for spending a budget, not an observation or a redemption.
//! Learn clock-time profiles per kind of day and reserve a growing share
//! of the remaining area for the last session before the deadline.
use super::{
    BIN, DAY, HOUR, Point, Sample, WEEK, WeightedOptions, Window, area, date, local_hour, ord,
    weekend, weighted,
};
use chrono::TimeZone;
use quota_model::observation::{CreditExpiry, LiveQuota};

pub(super) fn target(
    provider: &LiveQuota,
    win: Window<'_>,
    now: i64,
    opts: WeightedOptions,
) -> Option<u64> {
    if !opts.credit_deadline || win.period != WEEK {
        return None;
    }
    provider
        .credit_expiries
        .iter()
        .filter_map(|expiry| match expiry {
            CreditExpiry::EpochMs(t) => i64::try_from(*t).ok(),
            CreditExpiry::Rfc3339(s) => chrono::DateTime::parse_from_rfc3339(s)
                .ok()
                .map(|v| v.timestamp_millis()),
        })
        .filter(|&t| now < t && t < win.reset)
        .min()
        .map(|v| v as u64)
}

pub(super) fn guide<T: TimeZone>(
    tz: &T,
    rows: &[Sample<'_>],
    win: Window<'_>,
    now: i64,
    end: i64,
    left: f64,
    opts: WeightedOptions,
) -> Vec<Point> {
    if left == 0. {
        return super::flat(now, end, left);
    }
    let data = weighted::collect(tz, rows, win, now, opts, true);
    let learned = data.as_ref().filter(|d| d.all.mean() > 0.).map(|d| {
        let days = d.all.dates.len() as f64;
        let trust = (d.all.observed as f64 / (2 * DAY) as f64).min(1.) * (days / 3.).min(1.);
        // Sparse coverage needs more smoothing. Ease in a separate weekend
        // shape only when both groups have several observed dates.
        let sigma = opts.sigma_minutes as f64 * (1.6 - 0.6 * trust);
        let group_trust = d
            .groups
            .iter()
            .map(|g| {
                (g.dates.len().saturating_sub(1) as f64 / 2.).min(1.)
                    * (g.observed as f64 / DAY as f64).min(1.)
            })
            .fold(1., f64::min);
        let groups =
            (group_trust > 0.).then(|| d.groups.each_ref().map(|g| weighted::smooth(g, sigma)));
        let base = weighted::smooth(&d.all, sigma);
        move |t: f64| {
            let h = local_hour(tz, t / HOUR as f64);
            let mut v = base.at(h);
            if let (Some(groups), Some(day)) = (&groups, date(tz, t)) {
                let by_day = groups[weekend(ord(day)) as usize].at(h);
                v += (by_day - v) * group_trust;
            }
            let mut weight = 1. - trust + trust * v / d.all.mean();
            if let Some(recent) = d.recent_rate {
                let mix = 0.55 * (-(t - now as f64) / HOUR as f64).exp();
                weight += (recent / d.all.mean() - weight) * mix;
            }
            weight.max(0.01)
        }
    });
    let span = end - now;
    let rush = i64::from(opts.deadline_minutes.clamp(5, 360)) * 60_000;
    // Include the shoulder explicitly. A very short remaining span still
    // gets a curved ending rather than a single straight segment.
    let shoulder = (end - rush).max(now);
    let mut times = vec![now];
    let mut t = now + BIN;
    while t < shoulder {
        times.push(t);
        t += BIN;
    }
    if shoulder > now {
        times.push(shoulder);
    }
    for i in 1..=32 {
        times.push(shoulder + (end - shoulder) * i / 32);
    }
    times.dedup();
    let mut base: Vec<_> = times
        .iter()
        .map(|&t| (t as f64, learned.as_ref().map_or(1., |f| f(t as f64))))
        .collect();
    let terminal: Vec<_> = times
        .iter()
        .map(|&t| {
            let x = (t - shoulder).max(0) as f64 / (end - shoulder) as f64;
            (t as f64, x.powi(3))
        })
        .collect();
    // Close to reset the same outstanding balance buys a much taller peak.
    // Preserve total area exactly. No historical-rate ceiling or fictitious refill.
    let share = 0.80 * (rush as f64 / span as f64).min(1.);
    let a = area(&base);
    let b = area(&terminal);
    for ((_, v), (_, tail)) in base.iter_mut().zip(terminal) {
        *v = left * ((1. - share) * *v / a + share * tail / b);
    }
    base
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Mode, calculate_in};
    use chrono::Utc;
    use serde_json::json;
    #[test]
    fn only_adaptive_uses_next_weekly_credit_without_moving_reset() {
        let now = 1_800_000_000_000i64;
        let reset = now + 2 * DAY;
        let credit = now + HOUR;
        let iso = chrono::DateTime::from_timestamp_millis(credit)
            .unwrap()
            .to_rfc3339();
        let s = json!({"providers":{"codex":{"dataAt":now,"data":{"credits":2,"creditExpiries":[null,now-1,now+DAY,iso],
            "windows":[{"id":"secondary_window","periodMs":WEEK,"resetAt":reset,"usedPercent":64},
                       {"id":"primary_window","periodMs":5*HOUR,"resetAt":now+3*HOUR,"usedPercent":70}]}}}});
        for mode in Mode::ALL {
            let plots = calculate_in(&s, mode, now as u64, &Utc).unwrap();
            let p = &plots[0];
            assert_eq!(p.reset_at, reset as u64);
            assert_eq!(plots[1].credit_target, None);
            if mode == Mode::Off {
                assert!(p.guide.is_empty());
                continue;
            }
            assert!((p.total - 36.).abs() < 1e-8);
            if mode == Mode::Adaptive {
                assert_eq!(p.credit_target, Some(credit as u64));
                assert!(p.guide.last().unwrap()[0] < 1.);
                assert!(p.max > 100.);
            } else {
                assert_eq!(p.credit_target, None);
                assert_eq!(p.guide.last().unwrap()[0], 1.);
            }
        }
    }

    #[test]
    fn weekday_weekend_and_last_minute_remain_distinct() {
        let win = Window {
            id: "secondary_window",
            period: WEEK,
            reset: 3 * WEEK,
        };
        let mut rows = vec![];
        // 1970-01-01 is Thursday. Two weeks at constant rates within each day type.
        for d in 0..14 {
            let mut x = 100.;
            for h in 0..=24 {
                let t = d * DAY + h * HOUR;
                rows.push(Sample {
                    t,
                    window: Window {
                        reset: (d / 7 + 1) * WEEK,
                        ..win
                    },
                    remaining: x,
                    interval: HOUR,
                    plan: None,
                    capped: false,
                });
                x -= if matches!(d % 7, 2 | 3) { 0.04 } else { 0.4 };
            }
        }
        let now = 2 * WEEK;
        let p = guide(&Utc, &rows, win, now, 3 * WEEK, 40., Default::default());
        let at = |h: i64| p.iter().find(|p| p.0 == (now + h * HOUR) as f64).unwrap().1;
        assert!(at(36) > at(60) * 2.);
        let late = guide(
            &Utc,
            &[],
            win,
            3 * WEEK - 60_000,
            3 * WEEK,
            40.,
            Default::default(),
        );
        assert!(late.last().unwrap().1 > late[0].1 * 3.);
        assert!((area(&late) - 40.).abs() < 1e-8);
    }
}
