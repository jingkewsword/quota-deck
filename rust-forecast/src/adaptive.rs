//! Allocate remaining quota without changing observations or redeeming credits.
use super::{
    BIN, DAY, HOUR, Point, SAME_WINDOW_RESET_TOLERANCE_MS, Sample, WEEK, WeightedOptions, Window,
    area, date, local_hour, ord, weekend, weighted,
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
    next_credit(&provider.credit_expiries, now, win.reset).map(|v| v as u64)
}

pub(super) fn next_credit(dates: &[CreditExpiry], now: i64, reset: i64) -> Option<i64> {
    dates
        .iter()
        .filter_map(|expiry| match expiry {
            CreditExpiry::EpochMs(t) => i64::try_from(*t).ok(),
            CreditExpiry::Rfc3339(s) => chrono::DateTime::parse_from_rfc3339(s)
                .ok()
                .map(|v| v.timestamp_millis()),
        })
        .filter(|&t| now < t && t < reset)
        .min()
}

/// Pressure is fixed at refresh time for the entire projection.
pub(super) fn pressure(period: i64, remaining_ms: i64, opts: WeightedOptions) -> f64 {
    let full = i64::from(opts.deadline_minutes.clamp(5, 360)) * 60_000;
    let begin = (8 * full).min(period / 2).max(2 * full);
    let x = ((remaining_ms - full) as f64 / (begin - full) as f64)
        .clamp(0., 1.)
        .powi(2);
    1. - smoothstep(x)
}

#[derive(Debug, PartialEq)]
struct WeeklyEvidence {
    rate: f64,
    confidence: f64,
}

fn smoothstep(x: f64) -> f64 {
    let x = x.clamp(0., 1.);
    x * x * (3. - 2. * x)
}

fn scale_rates(points: &mut [Point], scale: f64) {
    for (_, rate) in points {
        *rate *= scale;
    }
}

// Exclude the fixed boundary vertex from both integrals so rescaling
// preserves the local budget and the segment leading out of it.
fn local_pace(points: &mut [Point], recent: f64) {
    let now = points[0].0;
    let n = points.partition_point(|p| p.0 <= now + 6. * HOUR as f64);
    if points[n - 1].0 - now < 2. * HOUR as f64 {
        return;
    }
    let local = &mut points[..n];
    let edge = std::mem::take(&mut local[n - 1].1);
    let budget = area(local);
    if budget > 0. {
        apply_recent_pace(&mut local[..n - 1], recent, Some(budget));
        let scale = budget / area(local);
        scale_rates(&mut local[..n - 1], scale);
    }
    local[n - 1].1 = edge;
}

fn apply_recent_pace(points: &mut [Point], recent: f64, weekly_budget: Option<f64>) {
    // Avoid amplifying a brief restart when scaling up a quiet weekly profile.
    let gain = weekly_budget.map_or(1., |left| (area(points) / left).min(1.));
    let now = points[0].0;
    for (t, v) in points {
        let ahead = (*t - now) / HOUR as f64;
        if ahead >= 6. {
            break;
        }
        let weight = 0.55 * (-ahead).exp() * (1. - ahead / 6.);
        let delta = recent - *v;
        *v += weight * if delta > 0. { delta * gain } else { delta };
    }
}

/// Only current-window demand can shorten a forecast learned across weeks.
fn weekly_evidence(
    rows: &[Sample<'_>],
    win: Window<'_>,
    now: i64,
    gap: f64,
) -> Option<WeeklyEvidence> {
    let from = (now - DAY).max(win.start());
    let gap = gap.clamp(1., 5.);
    let mut current = rows
        .iter()
        .rev()
        .copied()
        .filter(|p| p.t <= now)
        .take_while(|p| p.t >= from)
        .filter(|p| p.window.id == win.id && p.window.period == win.period);
    let last = current.next()?;
    let matches_window =
        |p: Sample<'_>| p.window.reset.abs_diff(win.reset) <= SAME_WINDOW_RESET_TOLERANCE_MS;
    if !matches_window(last) || (now - last.t) as f64 > last.interval as f64 * gap {
        return None;
    }

    // Gaps count towards the endpoint mean, but never teach pace or daily rhythm.
    let mut first = last;
    for older in current {
        // Samples are sorted, and the last row at a repeated time wins.
        if older.t == first.t {
            continue;
        }
        if !matches_window(older)
            || older.plan != first.plan
            || older.remaining < first.remaining
            || older.capped
            || first.capped
        {
            break;
        }
        first = older;
    }
    let span = last.t - first.t;
    (span > 4 * HOUR).then(|| WeeklyEvidence {
        rate: (first.remaining - last.remaining) * HOUR as f64 / span as f64,
        confidence: smoothstep((span - 4 * HOUR) as f64 / (DAY - 4 * HOUR) as f64),
    })
}

/// Leave the curve untouched unless the budget runs out by the cutoff.
fn fit_until_empty(points: &mut Vec<Point>, left: f64, scale: f64, latest: i64) -> bool {
    if scale <= 0. || !scale.is_finite() {
        return false;
    }
    let mut needed = left;
    for i in 1..points.len() {
        let (a, start) = points[i - 1];
        let (b, end) = points[i];
        let hours = (b - a) / HOUR as f64;
        let amount = (start + end) * 0.5 * hours * scale;
        if amount < needed {
            needed -= amount;
            continue;
        }
        // Integral of a linearly varying rate. This form also works for
        // a horizontal segment and avoids cancellation for nearly flat ones.
        let per_hour = needed / (scale * hours);
        let rate = (start * start + 2. * (end - start) * per_hour)
            .max(0.)
            .sqrt();
        let fraction = (2. * per_hour / (start + rate)).clamp(0., 1.);
        let at = a + fraction * (b - a);
        if at.round() > latest as f64 {
            return false;
        }
        points.truncate(i + 1);
        points[i] = (at, rate);
        scale_rates(points, scale);
        return true;
    }
    false
}

pub(super) fn guide<T: TimeZone>(
    tz: &T,
    rows: &[Sample<'_>],
    win: Window<'_>,
    now: i64,
    end: i64,
    left: f64,
    opts: WeightedOptions,
    continuing: bool,
) -> Vec<Point> {
    if left == 0. {
        return super::flat(now, end, left);
    }
    let weekly = win.period == WEEK;
    let data = weighted::collect(tz, rows, win, now, opts, true).filter(|d| d.all.mean() > 0.);
    let learned = data.as_ref().map(|d| {
        let sigma = f64::from(opts.sigma_minutes);
        let typical = d.all.mean();
        // Fade in a weekly rhythm over half a day of history, including prior weeks.
        let rhythm = if weekly {
            smoothstep(d.all.observed as f64 / (DAY / 2) as f64)
        } else {
            1.
        };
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
        let profile_for = |slots: &weighted::Slots| weighted::smooth(slots, sigma, weekly);
        let groups = (group_trust > 0.).then(|| d.groups.each_ref().map(profile_for));
        let base = profile_for(&d.all);
        let recent = today.zip(d.recent_days.as_ref()).map(|(day, days)| {
            let evidence = d
                .calendar
                .recent(day, local_hour(tz, now as f64 / HOUR as f64));
            let profile = (d.all.observed > DAY && days.mean() > 0.).then(|| profile_for(days));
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
                // A new routine can outweigh even a well-established weekly pattern.
                let near = 0.9 * (-ahead / 36.).exp2();
                if let Some(profile) = profile {
                    v += (profile.at(h) - v) * coverage * near;
                }
                // Keep measured rest unless the long-term pattern contradicts it.
                let contrast = ((v / typical - 0.05) / 0.15).clamp(0., 1.);
                let protect = 1. - contrast * (1. - near);
                v *= 1. - quiet * coverage * protect;
            }
            if day == today {
                v *= factor;
            }
            (typical * (1. - rhythm) + v * rhythm).max(0.)
        }
    });
    let span = end - now;
    // Sample even the last few minutes with enough resolution for the outline.
    let count = ((span + BIN - 1) / BIN).max(32).min(span);
    let mut base: Vec<_> = (0..=count)
        .map(|i| {
            let t = (now + span * i / count) as f64;
            (t, learned.as_ref().map_or(1., |f| f(t)))
        })
        .collect();
    let pace = data.as_ref().and_then(|d| d.recent_rate);
    if !weekly && let Some(recent) = pace {
        apply_recent_pace(&mut base, recent, None);
    }
    let expected = area(&base);
    let mean = expected * HOUR as f64 / span as f64;
    // Refit every refresh. Enter strictly above 8 h early, stay through exactly 6 h.
    let latest = end - if continuing { 6 * HOUR } else { 8 * HOUR + 1 };
    let depleted = weekly
        && learned.is_some()
        && latest > now
        && expected > left
        && weekly_evidence(rows, win, now, opts.gap_factor).is_some_and(|e| {
            // Sparse active samples can inflate the mean. Cap it without flattening peaks.
            let required = left * HOUR as f64 / span as f64;
            let rate = required + e.confidence * (mean.min(e.rate) - required);
            rate > required && fit_until_empty(&mut base, left, rate / mean, latest)
        });
    if !depleted {
        let mix = pressure(win.period, span, opts);
        for (t, v) in &mut base {
            // Soften isolated spikes towards a symmetric arch, even for an idle horizon.
            let x = (*t - now as f64) / span as f64;
            let sustained = 1. - 0.65 * (2. * x - 1.).powi(2);
            let relative = if mean > f64::EPSILON { *v / mean } else { 1. };
            let habit = relative / (1. + mix * (relative - 1.).max(0.));
            *v = (1. - mix) * habit + mix * sustained;
        }
        let scale = left / area(&base);
        scale_rates(&mut base, scale);
    }
    // Weekly momentum must not move the endpoint or redistribute the full week.
    if weekly && let Some(recent) = pace {
        local_pace(&mut base, recent);
    }
    base
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Mode, calculate_in};
    use chrono::Utc;
    use serde_json::json;

    fn week(reset: i64) -> Window<'static> {
        Window {
            id: "secondary_window",
            period: WEEK,
            reset,
        }
    }

    fn sample(window: Window<'static>, t: i64, interval: i64, remaining: f64) -> Sample<'static> {
        Sample {
            window,
            t,
            interval,
            remaining,
            plan: None,
            capped: false,
            credit_deadline: None,
        }
    }

    fn forecast(rows: &[Sample], win: Window, now: i64, left: f64) -> Vec<Point> {
        let points = guide(
            &Utc,
            rows,
            win,
            now,
            win.reset,
            left,
            Default::default(),
            false,
        );
        assert!((area(&points) - left).abs() < 1e-8);
        points
    }

    #[test]
    fn depletion_integrates_quiet_hours_and_interpolates_the_final_segment() {
        let t = |h: f64| h * HOUR as f64;
        let mut curve = vec![(0., 0.), (t(2.), 0.), (t(4.), 8.), (t(6.), 8.)];
        let original = curve.clone();
        // After two idle hours, one unit is spent halfway up the half-scale ramp.
        assert!(!fit_until_empty(&mut curve, 1., 0.5, 3 * HOUR - 1));
        assert_eq!(curve, original);
        assert!(fit_until_empty(&mut curve, 1., 0.5, WEEK));
        assert_eq!(curve, vec![(0., 0.), (t(2.), 0.), (t(3.), 2.)]);
        let mut falling = vec![(0., 8.), (t(2.), 0.)];
        assert!(fit_until_empty(&mut falling, 6., 1., WEEK));
        assert_eq!(falling.last(), Some(&(t(1.), 4.)));
    }

    #[test]
    fn weekly_evidence_uses_elapsed_time_and_requires_a_fresh_endpoint() {
        let now = 2 * WEEK;
        let win = week(now + 60 * HOUR);
        let reading = |ago: i64, remaining| Sample {
            plan: Some("plus"),
            ..sample(win, now - ago * HOUR, HOUR, remaining)
        };
        let evidence = |rows: &[Sample<'_>]| weekly_evidence(rows, win, now, 1.5);
        assert_eq!(evidence(&[reading(96, 90.), reading(0, 5.)]), None);
        let mut stale: Vec<_> = (6..=18).rev().map(|h| reading(h, 36. + h as f64)).collect();
        assert_eq!(evidence(&stale), None);
        stale.push(reading(0, 5.));
        assert_eq!(evidence(&stale).unwrap().rate, (54. - 5.) / 18.);

        let mut full: Vec<_> = (0..=24)
            .rev()
            .map(|h| reading(h, 25. + 2. * h as f64))
            .collect();
        let day = evidence(&full).unwrap();
        assert_eq!(day.rate, 2.);
        let mut intermittent = full.clone();
        intermittent.drain(15..19);
        assert_eq!(evidence(&intermittent), Some(day));
        let mut capped = full.clone();
        for row in &mut capped[..20] {
            row.capped = true;
        }
        assert_eq!(
            evidence(&capped),
            None,
            "short-window caps are not observations"
        );
        for row in &mut full[20..] {
            row.remaining += 20.;
        }
        assert_eq!(evidence(&full), None, "do not reuse pre-recovery usage");
    }

    #[test]
    fn short_history_keeps_guidance_without_repeating_a_single_burst_all_week() {
        let now = 3 * HOUR;
        let win = week(WEEK);
        let rows: Vec<_> = (0..=36)
            .map(|i| {
                let left = if i < 5 { 100. } else { 99. };
                sample(win, i * HOUR / 12, HOUR / 12, left)
            })
            .collect();
        let line = forecast(&rows, win, now, 99.);
        assert_eq!(line.last().unwrap().0, WEEK as f64);
        let next_day = line.iter().filter(|(time, _)| (*time as i64) >= DAY);
        let high = next_day.clone().map(|p| p.1).fold(0., f64::max);
        let low = next_day.map(|p| p.1).fold(f64::MAX, f64::min);
        assert!(low > 0. && high < 2. * low);
    }

    #[test]
    fn quiet_hours_do_not_multiply_a_short_restart_by_the_budget_scale() {
        let mut curve: Vec<_> = (0..=48).map(|i| ((i * BIN) as f64, 0.1)).collect();
        let left = 60.;
        let measured = 4.;
        apply_recent_pace(&mut curve, measured, Some(left));
        let scale = left / area(&curve);
        let boost = (curve[0].1 - curve[24].1) * scale;
        assert!(boost > 0. && boost <= measured);
        assert_eq!(curve[24].1, 0.1);
    }

    #[test]
    fn fresh_quota_after_four_days_offline_keeps_deadline_guidance() {
        let now = 2 * WEEK;
        let reset = now + 60 * HOUR;
        let previous_reset = reset - WEEK;
        let data = |at, used| {
            json!({"windows":[{"id":"secondary_window","periodMs":WEEK,
                "resetAt":at,"usedPercent":used}]})
        };
        let sample = |at, interval, data| json!({"provider":"codex","timestampMs":at,"sampleIntervalMs":interval,"data":data});
        let history: Vec<_> = (1..=48)
            .rev()
            .map(|i| {
                sample(
                    previous_reset - i * HOUR,
                    HOUR,
                    data(previous_reset, (48 - i) * 2),
                )
            })
            .chain([
                sample(now - 96 * HOUR, 5 * 60_000, data(reset, 10)),
                sample(now, 5 * 60_000, data(reset, 95)),
            ])
            .collect();
        // Prior weeks can teach shape but cannot establish current demand.
        let snapshot = json!({
            "providers":{"codex":{"dataAt":now,"data":data(reset, 95)}},
            "history":history
        });
        let p = calculate_in(&snapshot, Mode::Adaptive, now as u64, &Utc)
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(p.budget.unwrap().depletion_at, None);
        assert_eq!(p.guide.last().unwrap()[0], 1.);
        assert!((p.total - 5.).abs() < 1e-7);
    }

    #[test]
    fn weekly_guide_spends_only_the_balance_and_keeps_the_real_deadline() {
        let now = 2 * WEEK;
        let plot =
            |hours_left: i64, hours_observed: i64, hourly: i64, coupon: Option<i64>, mode| {
                let reset = now + hours_left * HOUR;
                let data = |used: i64| {
                    json!({"windows":[{"id":"secondary_window",
                "periodMs":WEEK,"resetAt":reset,"usedPercent":used}],
                "credits":1,"creditExpiries":[coupon.map(|h|now+h*HOUR)]})
                };
                let history: Vec<_> = (0..=hours_observed)
                    .map(|i| {
                        json!({
                            "provider":"codex","timestampMs":now-i*HOUR,"sampleIntervalMs":HOUR,
                            "data":data(60-i*hourly)
                        })
                    })
                    .rev()
                    .collect();
                let snapshot =
                    json!({"providers":{"codex":{"dataAt":now,"data":data(60)}},"history":history});
                let opts = WeightedOptions {
                    deadline_minutes: 360,
                    ..Default::default()
                };
                let p = crate::calculate_with_options_in(&snapshot, mode, now as u64, &Utc, opts)
                    .unwrap()
                    .pop()
                    .unwrap();
                assert!((p.total - 40.).abs() < 1e-7);
                assert_eq!(p.reset_at, reset as u64);
                p
            };
        let early = plot(80, 24, 1, None, Mode::Adaptive);
        let budget = early.budget.unwrap();
        assert_eq!(budget.depletion_at, Some((now + 40 * HOUR) as u64));
        assert_eq!(budget.duration_ms, (40 * HOUR) as u64);
        assert_eq!(budget.mean_per_hour, 1.);
        assert_eq!(budget.pressure, 0.);
        assert!(early.guide.last().unwrap()[0] < 1.);
        for (hours, history, hourly) in [(48, 24, 1), (30, 24, 1), (80, 2, 1)] {
            let p = plot(hours, history, hourly, None, Mode::Adaptive);
            assert_eq!(p.budget.unwrap().depletion_at, None);
            assert_eq!(p.guide.last().unwrap()[0], 1.);
        }
        for mode in [Mode::Daily, Mode::Advanced] {
            assert_eq!(plot(80, 24, 1, None, mode).guide.last().unwrap()[0], 1.);
        }
        let coupon = plot(80, 24, 1, Some(12), Mode::Adaptive);
        assert_eq!(coupon.credit_target, Some((now + 12 * HOUR) as u64));
        assert_eq!(coupon.budget.unwrap().depletion_at, None);
        assert_eq!(coupon.budget.unwrap().duration_ms, (12 * HOUR) as u64);
    }

    #[test]
    fn wholly_idle_horizon_keeps_the_budget_finite() {
        let win = week(WEEK);
        let rows: Vec<_> = (0_i64..=26)
            .map(|h| sample(win, h * HOUR, HOUR, 100. - (h - 8).clamp(0, 16) as f64))
            .collect();
        let opts = WeightedOptions {
            sigma_minutes: 5,
            ..Default::default()
        };
        let points = guide(&Utc, &rows, win, 26 * HOUR, 30 * HOUR, 84., opts, false);
        assert!((area(&points) - 84.).abs() < 1e-8);
        assert!(points.iter().all(|p| p.1.is_finite() && p.1 >= 0.));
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
                assert!(p.max.is_finite() && p.max >= 36.);
            } else {
                assert_eq!(p.credit_target, None);
                assert_eq!(p.guide.last().unwrap()[0], 1.);
            }
        }
    }

    #[test]
    fn last_minute_budget_stays_finite_and_reaches_reset() {
        let win = week(WEEK);
        let late = forecast(&[], win, WEEK - 60_000, 40.);
        assert_eq!(late.last().unwrap().0, WEEK as f64);
        assert!(late.windows(2).all(|p| p[0].0 < p[1].0));
        assert!(late.iter().all(|p| p.1.is_finite() && p.1 >= 0.));
    }

    #[test]
    fn adaptive_history_does_not_extend_advanced_lookback() {
        let now = 4 * WEEK;
        let win = week(now + WEEK);
        let rows = [
            sample(week(WEEK), 0, HOUR, 100.),
            sample(week(WEEK), HOUR, HOUR, 80.),
            sample(win, now, HOUR, 100.),
            sample(win, now + HOUR, HOUR, 99.),
        ];
        let advanced =
            |r: &[Sample<'_>]| weighted::fit(&Utc, r, win, now + HOUR, Default::default()).unwrap();
        assert_eq!(advanced(&rows).at(0.5), advanced(&rows[2..]).at(0.5));
    }
}
