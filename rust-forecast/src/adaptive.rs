//! Guidance for spending a budget, not an observation or a redemption.
//! Deadline pressure is determined once per refresh. It never grows just
//! because a plotted point is farther to the right in the same forecast.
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

/// A single mixture coefficient for the WHOLE projection. The default weekly
/// transition starts at 8 h, with a broad sustained effort by the final hour.
/// Shorter meters keep their learned shape for the first half of the cycle.
pub(super) fn pressure(period: i64, remaining_ms: i64, opts: WeightedOptions) -> f64 {
    let full = i64::from(opts.deadline_minutes.clamp(5, 360)) * 60_000;
    let begin = (8 * full).min(period / 2).max(2 * full);
    let x = ((remaining_ms - full) as f64 / (begin - full) as f64)
        .clamp(0., 1.)
        .powi(2);
    1. - x * x * (3. - 2. * x)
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
        // Keep Advanced's observed daily rhythm, including quiet hours.
        // Only splitting that rhythm by day type needs multiple dates.
        let sigma = f64::from(opts.sigma_minutes);
        let typical = d.all.mean();
        let today = date(tz, now as f64).map(ord);
        let week = today.and_then(|day| d.calendar.fit(day, sigma));
        let group_trust = d.calendar.group_coverage()
            * d.groups
                .iter()
                .map(|g| {
                    (g.dates.len().saturating_sub(1) as f64 / 2.).min(1.)
                        * (g.observed as f64 / DAY as f64).min(1.)
                })
                .fold(1., f64::min);
        let groups =
            (group_trust > 0.).then(|| d.groups.each_ref().map(|g| weighted::smooth(g, sigma)));
        let base = weighted::smooth(&d.all, sigma);
        let recent = today.zip(d.recent_days.as_ref()).map(|(day, days)| {
            let evidence = d
                .calendar
                .recent(day, local_hour(tz, now as f64 / HOUR as f64));
            let profile =
                (d.all.observed > DAY && days.mean() > 0.).then(|| weighted::smooth(days, sigma));
            (evidence, profile)
        });
        let expected = move |day: i32, h: f64| {
            let mut v = base.at(h);
            if let Some(groups) = &groups {
                let by_day = groups[weekend(day) as usize].at(h);
                v += (by_day - v) * group_trust;
            }
            week.as_ref().map_or(v, |p| p.blend(day, h, v))
        };
        // Only adjust the rest of today, never future dates or the history.
        let factor = today.map_or(1., |day| {
            d.calendar.today_factor(day, typical, |h| expected(day, h))
        });
        move |t: f64| {
            let h = local_hour(tz, t / HOUR as f64);
            let day = date(tz, t).map(ord);
            let mut v = expected(day.unwrap_or_default(), h);
            let ahead = (t - now as f64) / HOUR as f64;
            if let Some((evidence, profile)) = &recent {
                let (coverage, quiet) = evidence.evidence(h);
                // Short horizons favor the latest matching clock times.
                // Even a fully learned week should not erase a new routine.
                let near = 0.9 * (-ahead / 36.).exp2();
                if let Some(profile) = profile {
                    v += (profile.at(h) - v) * coverage * near;
                }
                // Without reliable contrary evidence, keep measured rest
                // across the full projection instead of filling it with noise.
                let contrast = ((v / typical - 0.05) / 0.15).clamp(0., 1.);
                let protect = 1. - contrast * (1. - near);
                v *= 1. - quiet * coverage * protect;
            }
            if day == today {
                v *= factor;
            }
            if let Some(recent) = d.recent_rate {
                let mix = 0.55 * (-ahead).exp() * (1. - ahead / 6.).max(0.);
                v += (recent - v) * mix;
            }
            v.max(0.)
        }
    });
    let span = end - now;
    let mix = pressure(win.period, span, opts);
    // Sample even the last few minutes with enough resolution for the outline.
    let count = ((span + BIN - 1) / BIN).max(32).min(span);
    let mut base: Vec<_> = (0..=count)
        .map(|i| {
            let t = (now + span * i / count) as f64;
            (t, learned.as_ref().map_or(1., |f| f(t)))
        })
        .collect();
    let mean = area(&base) * HOUR as f64 / span as f64;
    for (t, v) in &mut base {
        // Symmetric shoulders: start working now, with no preferential weight
        // for the last minute. Soften isolated historical spikes as time runs out.
        let x = (*t - now as f64) / span as f64;
        let sustained = 1. - 0.55 * (2. * x - 1.).powi(4);
        // The entire remaining window can fall inside a learned idle period.
        // In that case keep a finite budget and still apply deadline pressure.
        let relative = if mean > f64::EPSILON { *v / mean } else { 1. };
        let habit = relative / (1. + mix * (relative - 1.).max(0.));
        *v = (1. - mix) * habit + mix * sustained;
    }
    // An idle user sees the entire band rise on the next refresh. When usage
    // tracks the target, remaining budget and duration fall together instead.
    let scale = left / area(&base);
    for (_, v) in &mut base {
        *v *= scale;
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
    fn measured_nights_follow_advanced_even_on_day_one_but_gaps_are_not_rest() {
        // Sunday through Wednesday: only one weekend date, so no day-type split yet.
        let now = 6 * DAY + 14 * HOUR;
        let win = Window {
            id: "secondary_window",
            period: WEEK,
            reset: now + 2 * DAY,
        };
        let opts = WeightedOptions::default();
        for (hours, offline) in [(12, false), (24, false), (72, false), (72, true)] {
            let mut rows = Vec::new();
            let mut remaining = 100.;
            for i in 0..=hours * 12 {
                let t = now - hours * HOUR + i * HOUR / 12;
                let hour = (t % DAY) / HOUR;
                if offline && hour < 8 {
                    continue;
                }
                rows.push(Sample {
                    t,
                    window: win,
                    remaining,
                    interval: HOUR / 12,
                    plan: None,
                    capped: false,
                });
                if hour >= 8 {
                    remaining -= 0.05;
                }
            }
            let advanced = weighted::fit(&Utc, &rows, win, now, opts).unwrap();
            let points = guide(&Utc, &rows, win, now, win.reset, remaining, opts);
            let at = |h: i64| {
                points
                    .iter()
                    .find(|p| p.0 == (7 * DAY + h * HOUR) as f64)
                    .unwrap()
                    .1
            };
            let ratio = at(4) / at(12);
            // A fully observed rest may reach zero even where Gaussian tails
            // leave a small positive rate in Advanced.
            assert!(ratio <= advanced.at(4.) / advanced.at(12.) + 1e-5);
            if !offline && hours >= 24 {
                assert_eq!(at(4), 0.);
                assert_eq!(points[152].1, 0.); // second forecast night, 04:00
            }
            assert!(if offline { ratio > 0.99 } else { ratio < 0.05 });
            assert!((area(&points) - remaining).abs() < 1e-8);
        }
    }

    #[test]
    fn wholly_idle_horizon_keeps_the_budget_finite() {
        let win = Window {
            id: "secondary_window",
            period: WEEK,
            reset: WEEK,
        };
        let rows: Vec<_> = (0_i64..=26)
            .map(|h| Sample {
                t: h * HOUR,
                window: win,
                remaining: 100. - (h - 8).clamp(0, 16) as f64,
                interval: HOUR,
                plan: None,
                capped: false,
            })
            .collect();
        let opts = WeightedOptions {
            sigma_minutes: 5,
            ..Default::default()
        };
        let points = guide(&Utc, &rows, win, 26 * HOUR, 30 * HOUR, 84., opts);
        assert!((area(&points) - 84.).abs() < 1e-8);
        assert!(points[points.len() / 2].1 > points[0].1);
    }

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
                assert!(p.max > 36. && p.max < 50.);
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
        assert_eq!(late.last().unwrap().1, late[0].1);
        assert!(late[late.len() / 2].1 > 2400.);
        assert!((area(&late) - 40.).abs() < 1e-8);
    }

    #[test]
    fn weekly_fit_learns_different_weekdays_without_changing_advanced() {
        // Unix day zero is Thursday. Repeated busy Thursdays, quiet Fridays,
        // including a single holiday on the most recent Thursday.
        let now = 8 * WEEK;
        let win = Window {
            id: "secondary_window",
            period: WEEK,
            reset: now + WEEK,
        };
        let mut rows = vec![];
        for w in 0..8 {
            let mut remaining = 100.;
            for h in 0..=168 {
                rows.push(Sample {
                    window: Window {
                        reset: (w + 1) * WEEK,
                        ..win
                    },
                    t: w * WEEK + h * HOUR,
                    remaining,
                    interval: HOUR,
                    plan: None,
                    capped: false,
                });
                remaining -= match h / 24 {
                    0 if w == 7 => 0.,
                    0 => 0.9,
                    1 => 0.1,
                    _ => 0.4,
                };
            }
        }
        let opts = WeightedOptions::default();
        let last_two = &rows[6 * 169..];
        let adv = |r: &[Sample<'_>]| weighted::fit(&Utc, r, win, now, opts).unwrap();
        assert_eq!(adv(&rows).at(12.), adv(last_two).at(12.));
        let ratio = |r: &[Sample<'_>]| {
            let p = guide(&Utc, r, win, now, win.reset, 50., opts);
            assert!((area(&p) - 50.).abs() < 1e-8);
            p[12 * 4].1 / p[36 * 4].1
        };
        // The near-term template blends out between Thursday and Friday.
        // Both runs see the same three recent days. Only the longer one can
        // distinguish these weekdays beyond that horizon-dependent effect.
        let short = ratio(last_two);
        let long = ratio(&rows);
        assert!((0.8..1.25).contains(&short), "short {short}");
        assert!(long > short * 1.7, "short {short}, long {long}");
        let week = weighted::collect(&Utc, &rows, win, now, opts, true)
            .unwrap()
            .calendar
            .fit(ord(date(&Utc, now as f64).unwrap()), 90.)
            .unwrap();
        let thu = ord(date(&Utc, now as f64).unwrap());
        assert!(week.blend(thu, 12., 0.4) > 7. * week.blend(thu + 1, 12., 0.4));
    }

    #[test]
    fn recent_schedule_change_wins_nearby_but_weekly_habits_return_later() {
        let now = 8 * WEEK;
        let win = Window {
            id: "secondary_window",
            period: WEEK,
            reset: now + WEEK,
        };
        let mut rows = vec![];
        // Eight weeks of even activity. Over the last three days the user
        // starts sleeping at night and working more intensively at midday.
        for w in 0..8 {
            let mut left = 100.;
            for h in 0..=168 {
                let t = w * WEEK + h * HOUR;
                rows.push(Sample {
                    window: Window {
                        reset: (w + 1) * WEEK,
                        ..win
                    },
                    t,
                    remaining: left,
                    interval: HOUR,
                    plan: None,
                    capped: false,
                });
                left -= if t < now - 3 * DAY {
                    0.3
                } else {
                    match h % 24 {
                        0..=7 => 0.,
                        8..=15 => 0.6,
                        _ => 0.3,
                    }
                };
            }
        }
        let p = guide(&Utc, &rows, win, now, win.reset, 75., Default::default());
        let at = |day: usize, hour: usize| p[(day * 24 + hour) * 4].1;
        assert!(at(0, 4) < 0.1 * at(0, 12));
        assert!(at(1, 4) < at(3, 4) && at(3, 4) < at(6, 4));
        assert!(at(1, 12) > at(3, 12) && at(3, 12) > at(6, 12));
        assert!((area(&p) - 75.).abs() < 1e-8);
    }

    #[test]
    fn urgency_changes_between_snapshots_not_along_the_time_axis() {
        let win = Window {
            id: "secondary_window",
            period: WEEK,
            reset: WEEK,
        };
        let snapshot = |hours: i64, left: f64| {
            let rows = guide(
                &Utc,
                &[],
                win,
                WEEK - hours * HOUR,
                WEEK,
                left,
                Default::default(),
            );
            assert!((area(&rows) - left).abs() < 1e-8);
            assert!(rows.windows(2).all(|p| p[0].0 < p[1].0));
            for (a, b) in rows.iter().zip(rows.iter().rev()) {
                assert!((a.1 - b.1).abs() < 1e-8);
            }
            rows
        };
        let early = snapshot(8, 40.);
        let idle = snapshot(4, 40.);
        let on_track = snapshot(4, 20.);
        let fast = snapshot(4, 10.);
        assert!(idle.iter().all(|p| p.1 > early[0].1));
        assert!(fast.iter().all(|p| p.1 < early[0].1));
        for (a, b) in idle.iter().zip(on_track.iter()) {
            assert!((a.1 - 2. * b.1).abs() < 1e-8);
        }
        let peak = idle.iter().map(|p| p.1).fold(0., f64::max);
        assert!(idle.iter().filter(|p| p.1 > 0.8 * peak).count() > idle.len() / 2);
        assert!(idle.last().unwrap().1 < peak);
        assert_eq!(pressure(WEEK, 8 * HOUR, Default::default()), 0.);
        assert_eq!(pressure(WEEK, HOUR, Default::default()), 1.);
    }
}
