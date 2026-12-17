//! Guidance for spending a budget, not an observation or a redemption.
//! Deadline pressure is determined once per refresh. It never grows just
//! because a plotted point is farther to the right in the same forecast.
use super::{
    BIN, DAY, HOUR, Point, Sample, WEEK, WEEKLY_JITTER_MS, WeightedOptions, Window, area, date,
    local_hour, ord, weekend, weighted,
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

/// A single mixture coefficient for the WHOLE projection. The default weekly
/// transition starts at 8 h, with a broad sustained effort by the final hour.
/// Shorter meters keep their learned shape for the first half of the cycle.
pub(super) fn pressure(period: i64, remaining_ms: i64, opts: WeightedOptions) -> f64 {
    let full = i64::from(opts.deadline_minutes.clamp(5, 360)) * 60_000;
    let begin = (8 * full).min(period / 2).max(2 * full);
    let x = ((remaining_ms - full) as f64 / (begin - full) as f64)
        .clamp(0., 1.)
        .powi(2);
    1. - smoothstep(x)
}

/// Read-only diagnostics for paired replays. The blend is not a probability.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeeklyEvidence {
    pub rate: f64,
    pub confidence: f64,
    pub support_hours: f64,
    shape: Option<super::sparse::Shape>,
}

impl WeeklyEvidence {
    /// Bounded agreement, with one point for integer rounding.
    pub fn agreement(predicted: f64, actual: f64) -> f64 {
        1. - (actual - predicted).abs() / (1. + actual + predicted)
    }

    /// Expected demand before any budget or deadline normalization.
    pub fn consumption<T: TimeZone>(&self, tz: &T, start: u64, end: u64) -> Option<f64> {
        let span = end.checked_sub(start)?;
        if span > WEEK as u64 || end > 9_007_199_254_740_991 {
            return None;
        }
        Some(
            self.rate
                * self.shape.map_or(span as f64 / HOUR as f64, |s| {
                    s.integral(tz, start as i64, end as i64)
                }),
        )
    }

    /// Earliest modeled exhaustion on or before the actual quota reset.
    /// No suggestion curve, credit deadline or budget normalization is used.
    /// Call with the current observed balance, not a predicted balance.
    pub fn expected_depletion_at<T: TimeZone>(
        &self,
        tz: &T,
        now: u64,
        reset: u64,
        remaining: f64,
    ) -> Option<u64> {
        if reset < now || !remaining.is_finite() || remaining < 0. {
            return None;
        }
        let expected = self.consumption(tz, now, reset)?;
        if remaining == 0. {
            return Some(now);
        }
        if expected < remaining {
            return None;
        }
        let (mut low, mut high) = (now, reset);
        while low < high {
            let mid = low + (high - low) / 2;
            if self.consumption(tz, now, mid)? >= remaining {
                high = mid;
            } else {
                low = mid + 1;
            }
        }
        Some(low)
    }
}

fn smoothstep(x: f64) -> f64 {
    let x = x.clamp(0., 1.);
    x * x * (3. - 2. * x)
}

fn apply_short_window_pace(points: &mut [Point], recent: f64) {
    let now = points[0].0;
    for (t, v) in points {
        let ahead = (*t - now) / HOUR as f64;
        if ahead >= 6. {
            break;
        }
        let weight = 0.55 * (-ahead).exp() * (1. - ahead / 6.);
        *v += weight * (recent - *v);
    }
}

// The weekly budget and its end are already fixed. Move spend between the
// first half hour and a broad shoulder, integrating on the actual plot grid.
fn apply_weekly_pace(points: &mut [Point], recent: f64, weight: f64) {
    const FADE_HOURS: f64 = 0.5;
    let now = points[0].0;
    let count = points.partition_point(|p| p.0 <= now + 6. * HOUR as f64);
    let local = &mut points[..count];
    let hours = (local[count - 1].0 - now) / HOUR as f64;
    if hours < 2. || weight <= 0. {
        return;
    }
    let shift = |(t, rate): Point| {
        let h = (t - now) / HOUR as f64;
        let near = weight * (1. - smoothstep(h / FADE_HOURS)) * (recent - rate);
        let x = ((h - FADE_HOURS) / (hours - FADE_HOURS)).clamp(0., 1.);
        let shoulder = rate * (4. * x * (1. - x)).powi(2);
        (near, shoulder)
    };
    // Each vertex contributes half of each adjacent segment's width.
    let mut change = 0.;
    let mut capacity = 0.;
    for pair in local.windows(2) {
        let (a, b) = (shift(pair[0]), shift(pair[1]));
        let width = pair[1].0 - pair[0].0;
        change += (a.0 + b.0) * width;
        capacity += (a.1 + b.1) * width;
    }
    if capacity <= 0. {
        return;
    }
    // Reduce the response instead of emptying a quiet stretch or inventing
    // a compensating peak. Measured rest stays at zero on the shoulder.
    let strength = if change.abs() > 0.35 * capacity {
        0.35 * capacity / change.abs()
    } else {
        1.
    };
    let correction = strength * change / capacity;
    for point in local {
        let (near, shoulder) = shift(*point);
        point.1 += strength * near - correction * shoulder;
    }
}

// A forward pass over non-overlapping intervals. No profile from later
// in the day and no normalized spending target enters a prediction.
#[derive(Default)]
struct Demand {
    hours: f64,
    used: f64,
    supported: f64,
    agreement: f64,
}

const BLOCK: i64 = 4 * HOUR;

impl Demand {
    fn add(&mut self, a: Sample, b: Sample) {
        let dt = b.t - a.t;
        if dt <= 0 {
            return;
        }
        let actual = a.remaining - b.remaining;
        let hours = dt as f64 / HOUR as f64;
        let evidence = hours.min(BLOCK as f64 / HOUR as f64);
        if actual == 0. {
            // Silence supplies no new evidence for active demand. Preserve
            // confidence for a day, then age the old activity smoothly.
            self.agreement *= (-(hours - 24.).max(0.) / 24.).exp2();
        } else {
            let quality = if self.supported >= 4. {
                let predicted = (self.used / self.hours * hours).min(a.remaining);
                // One point for integer reporting. Score an interval once,
                // before incorporating its actual spend into the next rate.
                WeeklyEvidence::agreement(predicted, actual)
            } else {
                1.
            };
            let retained = self.supported.min(24. - evidence);
            self.agreement =
                self.agreement * retained / self.supported.max(f64::EPSILON) + evidence * quality;
            self.supported = retained + evidence;
        }
        // One long break cannot displace all recent activity. Credit only
        // the corresponding share of its aggregate, never hourly samples.
        let span = hours.min(12.);
        let retained = self.hours.min(24. - span);
        self.used = self.used * retained / self.hours.max(f64::EPSILON) + actual * span / hours;
        self.hours = retained + span;
    }

    fn estimate(self) -> Option<WeeklyEvidence> {
        (self.supported >= 4.).then(|| WeeklyEvidence {
            rate: self.used / self.hours,
            shape: None,
            support_hours: self.supported,
            confidence: smoothstep((self.supported - 4.) / 20.) * self.agreement / self.supported,
        })
    }
}

fn weekly_evidence(
    rows: &[Sample<'_>],
    win: Window<'_>,
    now: i64,
    gap: f64,
) -> Option<WeeklyEvidence> {
    let gap = gap.clamp(1., 5.);
    let rows = &rows[..rows.partition_point(|p| p.t <= now)];
    let last = *rows.last()?;
    if last.window.reset.abs_diff(win.reset) > WEEKLY_JITTER_MS
        || (now - last.t) as f64 > last.interval as f64 * gap
    {
        return None;
    }
    let mut start = rows.len() - 1;
    while start > 0 {
        let a = rows[start - 1];
        if a.t < win.start()
            || a.window.reset.abs_diff(win.reset) > WEEKLY_JITTER_MS
            || !super::pace::usable_in_segment(a, rows[start])
        {
            break;
        }
        start -= 1;
    }

    let mut demand = Demand::default();
    let mut origin = rows[start];
    let mut last_change = origin;
    for pair in rows[start..].windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if a.remaining == b.remaining {
            continue;
        }
        // Coalesce plateaus independently of poll density. A long pause
        // ends the preceding activity block even if the app stayed open.
        let missing = !super::pace::continuous(a, b, gap);
        if missing || a.t - last_change.t >= BLOCK {
            demand.add(origin, last_change);
            demand.add(last_change, a);
            origin = a;
        }
        if missing || b.t - origin.t >= BLOCK {
            demand.add(origin, b);
            origin = b;
        }
        last_change = b;
    }
    demand.add(origin, last_change);
    demand.add(last_change, last);
    demand.estimate()
}

/// Keep the learned peaks and quiet hours. If the budget runs out well
/// before the deadline, stop inside the crossing segment. Otherwise leave
/// the original points untouched for the deadline allocation below.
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
        for (_, v) in points {
            *v *= scale;
        }
        return true;
    }
    false
}

#[cfg(test)]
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
    project(tz, rows, win, now, end, left, opts, continuing).0
}

fn sample_profile(now: i64, end: i64, weekly: bool, rate: impl Fn(f64) -> f64) -> Vec<Point> {
    let span = end - now;
    // Sample even the last few minutes with enough resolution for the outline.
    let count = ((span + BIN - 1) / BIN).max(32).min(span);
    (0..=count)
        .map(|i| {
            let t = now + span * i / count;
            // The weekly guide integrates up to its deadline using this
            // window's profile. A discontinuity after the deadline must
            // not supply the final trapezoid's right-hand rate.
            let lookup = if weekly && t == end { t - 1 } else { t };
            (t as f64, rate(lookup as f64))
        })
        .collect()
}

pub(super) fn project<T: TimeZone>(
    tz: &T,
    rows: &[Sample<'_>],
    win: Window<'_>,
    now: i64,
    end: i64,
    left: f64,
    opts: WeightedOptions,
    continuing: bool,
) -> (Vec<Point>, Option<WeeklyEvidence>) {
    if left == 0. {
        return (super::flat(now, end, left), None);
    }
    let data = weighted::collect(tz, rows, win, now, opts, true);
    let mut evidence = (win.period == WEEK)
        .then(|| weekly_evidence(rows, win, now, opts.gap_factor))
        .flatten();
    let today = date(tz, now as f64).map(ord);
    let half_life = opts.half_life_days.clamp(0.5, 14.);
    let interval_model = data.as_ref().filter(|d| !d.intervals.is_empty()).zip(today);
    let shape = interval_model.and_then(|(d, day)| {
        d.intervals.fit(
            day,
            half_life,
            d.all.mean(),
            d.calendar.measured(day, half_life),
        )
    });
    if let Some(e) = &mut evidence {
        // Guidance may downweight a pre-deadline rush when shaping an
        // allocation. Demand, by contrast, learns from what actually ran.
        e.shape = interval_model.and_then(|(d, day)| {
            d.intervals.fit(
                day,
                half_life,
                d.measured_mean,
                d.calendar.measured(day, half_life),
            )
        });
    }
    let learned = data.as_ref().filter(|d| d.all.mean() > 0.).map(|d| {
        // Keep Advanced's observed daily rhythm, including quiet hours.
        // Only splitting that rhythm by day type needs multiple dates.
        let sigma = f64::from(opts.sigma_minutes);
        let typical = d.all.mean();
        // Learn the shape before moving the endpoint. With less than half
        // a day across *all* history, start near an even allocation. An
        // established routine survives a weekly reset.
        let rhythm = if win.period == WEEK {
            smoothstep(d.all.observed as f64 / (DAY / 2) as f64)
        } else {
            1.
        };
        let week = today.and_then(|day| d.calendar.fit(day, sigma));
        let group_trust = d.calendar.group_coverage()
            * d.groups
                .iter()
                .map(|g| {
                    (g.dates.len().saturating_sub(1) as f64 / 2.).min(1.)
                        * (g.observed as f64 / DAY as f64).min(1.)
                })
                .fold(1., f64::min);
        let profile_for =
            |slots: &weighted::Slots| weighted::smooth(slots, sigma, win.period == WEEK);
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
            (typical * (1. - rhythm) + v * rhythm).max(0.)
        }
    });
    let span = end - now;
    let mix = pressure(win.period, span, opts);
    let mut base = sample_profile(now, end, win.period == WEEK, |t| {
        let fallback = evidence.map_or(1., |e| e.rate);
        let rate = learned.as_ref().map_or(fallback, |f| f(t));
        rate * shape.map_or(1., |s| s.at(local_hour(tz, t / HOUR as f64)))
    });
    let required = left * HOUR as f64 / span as f64;
    let pace = data
        .as_ref()
        .filter(|_| learned.is_some())
        .and_then(|d| d.recent_rate.map(|rate| (rate, d.weekly_weight)));
    if let Some((recent, _)) = pace.filter(|_| win.period != WEEK) {
        apply_short_window_pace(&mut base, recent);
    }
    let finish = |mut points: Vec<Point>, pressure: f64| {
        if let Some((recent, weight)) = pace.filter(|_| win.period == WEEK) {
            apply_weekly_pace(&mut points, recent, weight * (1. - pressure));
        }
        (points, evidence)
    };
    let expected = area(&base);
    let mean = expected * HOUR as f64 / span as f64;
    // Smooth profiles are conditional on observed time. Sparse active
    // samples can overstate normal throughput, so cap the mean, not peaks.
    // Millisecond timestamps: enter strictly above 8 h, stay through exactly 6 h.
    // Only the cutoff carries over. Always refit the curve from current evidence.
    let latest = end - if continuing { 6 * HOUR } else { 8 * HOUR + 1 };
    if let Some(e) = evidence.filter(|_| latest > now && expected > left) {
        let demand = mean.min(e.rate);
        let rate = required + e.confidence * (demand - required);
        if rate > required && fit_until_empty(&mut base, left, rate / mean, latest) {
            return finish(base, 0.);
        }
    }
    for (t, v) in &mut base {
        // Symmetric shoulders: start working now, with no preferential weight
        // for the last minute. Soften isolated historical spikes as time runs out.
        let x = (*t - now as f64) / span as f64;
        // An arch spanning the remaining time, with no cap on its absolute height.
        let sustained = 1. - 0.65 * (2. * x - 1.).powi(2);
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

    finish(base, mix)
}

#[cfg(test)]
mod stability;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Mode, calculate_in};
    use chrono::Utc;
    use serde_json::json;

    #[test]
    fn depletion_integrates_quiet_hours_and_interpolates_the_final_segment() {
        let t = |h: f64| h * HOUR as f64;
        let mut curve = vec![(0., 0.), (t(2.), 0.), (t(4.), 8.), (t(6.), 8.)];
        let original = curve.clone();
        // At half intensity the first two hours are quiet. One point of
        // quota is spent exactly halfway up the following two-hour ramp.
        assert!(!fit_until_empty(&mut curve, 1., 0.5, 3 * HOUR - 1));
        assert_eq!(curve, original);
        assert!(fit_until_empty(&mut curve, 1., 0.5, WEEK));
        assert_eq!(curve, vec![(0., 0.), (t(2.), 0.), (t(3.), 2.)]);
        assert!((area(&curve) - 1.).abs() < 1e-8);
        let mut falling = vec![(0., 8.), (t(2.), 0.)];
        assert!(fit_until_empty(&mut falling, 6., 1., WEEK));
        assert_eq!(falling.last(), Some(&(t(1.), 4.)));
    }

    #[test]
    fn weekly_evidence_ages_earlier_activity_but_never_assigns_a_burst_to_a_gap() {
        let now = 2 * WEEK;
        let win = Window {
            id: "secondary_window",
            period: WEEK,
            reset: now + 60 * HOUR,
        };
        let sample = |ago: i64, remaining| Sample {
            window: win,
            t: now - ago * HOUR,
            remaining,
            interval: HOUR,
            plan: Some("plus"),
            capped: false,
            credit_deadline: None,
            credits: None,
            boundary: false,
        };
        let evidence = |rows: &[Sample<'_>]| weekly_evidence(rows, win, now, 1.5);
        let cap =
            |rows: &[Sample<'_>]| evidence(rows).filter(|e| e.confidence > 0.).map(|e| e.rate);

        assert_eq!(cap(&[sample(96, 90.), sample(0, 5.)]), None);
        let mut stale: Vec<_> = (6..=18)
            .rev()
            .map(|ago| sample(ago, 36. + ago as f64))
            .collect();
        stale.push(sample(0, 5.));
        let prior = evidence(&stale).unwrap();
        assert!(
            (1. ..37. / 6.).contains(&prior.rate),
            "keep the jump bounded"
        );
        assert!(prior.confidence > 0. && prior.confidence < smoothstep(12. / 20.));

        let resumed: Vec<_> = std::iter::once(sample(96, 98.))
            .chain((0..=12).rev().map(|ago| sample(ago, 5. + 2. * ago as f64)))
            .collect();
        assert!((1. ..2.).contains(&cap(&resumed).unwrap()));
        assert_eq!(cap(&resumed[1..]), Some(2.));
        let twelve = evidence(&resumed).unwrap().confidence;
        let eight = evidence(&resumed[5..]).unwrap().confidence;
        assert!(0. < eight && eight < twelve && twelve < 1.);
        assert_eq!(cap(&resumed[9..]), None, "four hours are the lower edge");

        let full: Vec<_> = (0..=24)
            .rev()
            .map(|ago| sample(ago, 25. + 2. * ago as f64))
            .collect();
        assert_eq!(cap(&full), Some(2.));
        assert_eq!(evidence(&full).unwrap().confidence, 1.);
        let intermittent: Vec<_> = full
            .iter()
            .copied()
            .filter(|row| !(6..=9).contains(&((now - row.t) / HOUR)))
            .collect();
        assert!((cap(&intermittent).unwrap() - 2.).abs() < 1e-9);
        assert!(evidence(&intermittent).unwrap().confidence < 1.);
        let mut capped = full.clone();
        for row in capped.iter_mut().take(20) {
            row.capped = true;
        }
        assert_eq!(cap(&capped), None, "short-window caps are not observations");
        let mut refilled = full;
        for row in refilled.iter_mut().rev().take(5) {
            row.remaining += 20.;
        }
        assert_eq!(cap(&refilled), None, "do not reuse pre-recovery usage");
    }

    #[test]
    fn coverage_changes_the_horizon_gradually_at_four_eight_and_twelve_hours() {
        let win = Window {
            id: "secondary_window",
            period: WEEK,
            reset: WEEK,
        };
        let step = HOUR / 12;
        let rows: Vec<_> = (0..=288)
            .map(|i| Sample {
                window: win,
                t: i * step,
                remaining: 100. - i as f64 / 6.,
                interval: step,
                plan: None,
                capped: false,
                credit_deadline: None,
                credits: None,
                boundary: false,
            })
            .collect();
        let next_six = |i: usize| {
            let p = rows[i];
            let curve = guide(
                &Utc,
                &rows[..=i],
                win,
                p.t,
                win.reset,
                p.remaining,
                Default::default(),
                false,
            );
            assert!((area(&curve) - p.remaining).abs() < 1e-6);
            let duration = curve.last().unwrap().0 - curve[0].0;
            // Uniform input has a constant rate, even when the endpoint moves.
            (curve[0].1 * 6., duration / HOUR as f64)
        };
        for i in [48, 96, 144] {
            let (before, _) = next_six(i - 1);
            let (after, _) = next_six(i + 1);
            assert!((after - before).abs() < 0.2);
        }
        assert_eq!(next_six(48).1, 164.);
        assert!(next_six(96).1 < 160. - 8.);
        assert!((next_six(288).1 - 26.).abs() < 1e-6);
        let mut resumed = rows[..=240].to_vec();
        resumed.extend_from_slice(&rows[276..]);
        let trust = |n| {
            weekly_evidence(&resumed[..n], win, resumed[n - 1].t, 1.5).map_or(0., |e| e.confidence)
        };
        assert!(0. < trust(242) && trust(242) < trust(243));
        assert!(0. < trust(243) && trust(243) < trust(resumed.len()));
    }

    #[test]
    fn short_history_keeps_guidance_without_repeating_a_single_burst_all_week() {
        let now = 3 * HOUR;
        let win = Window {
            id: "secondary_window",
            period: WEEK,
            reset: WEEK,
        };
        let rows: Vec<_> = (0..=36)
            .map(|i| Sample {
                window: win,
                t: i * HOUR / 12,
                remaining: if i < 5 { 100. } else { 99. },
                interval: HOUR / 12,
                plan: None,
                capped: false,
                credit_deadline: None,
                credits: None,
                boundary: false,
            })
            .collect();
        let line = guide(
            &Utc,
            &rows,
            win,
            now,
            win.reset,
            99.,
            Default::default(),
            false,
        );
        assert_eq!(line.last().unwrap().0, WEEK as f64);
        assert!((area(&line) - 99.).abs() < 1e-7);
        let next_day = line.iter().filter(|(time, _)| (*time as i64) >= DAY);
        let high = next_day.clone().map(|p| p.1).fold(0., f64::max);
        let low = next_day.map(|p| p.1).fold(f64::MAX, f64::min);
        assert!(low > 0. && high > low && high < 2. * low);
    }

    #[test]
    fn quiet_hours_limit_the_restart_without_spending_the_distant_budget() {
        let mut curve: Vec<_> = (0..=48).map(|i| ((i * BIN) as f64, 0.1)).collect();
        let original = curve.clone();
        apply_weekly_pace(&mut curve, 4., 0.8);
        assert!(curve[0].1 > 0.1 && curve[0].1 < 0.55);
        assert!(curve[4..].iter().all(|p| (0.065..=0.1).contains(&p.1)));
        assert_eq!(curve[24..], original[24..]);
        assert!((area(&curve) - area(&original)).abs() < 1e-10);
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
        // The old window supplies a learned shape. A fresh live reading
        // still gets the existing guidance, with no claimed depletion time.
        let snapshot = json!({
            "providers":{"codex":{"dataAt":now,"data":data(reset, 95)}},
            "history":history
        });
        let p = crate::calculate_with_options_in(
            &snapshot,
            Mode::Adaptive,
            now as u64,
            &Utc,
            WeightedOptions {
                gap_factor: 1.5,
                ..Default::default()
            },
        )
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
        // Half a day of evidence blends deadline guidance and measured pace.
        let partial = plot(60, 12, 2, None, Mode::Adaptive).budget.unwrap();
        assert!(
            (now + 20 * HOUR..now + 52 * HOUR).contains(&(partial.depletion_at.unwrap() as i64))
        );
        assert_eq!(partial.pressure, 0.);
        assert_eq!(
            plot(36, 12, 2, None, Mode::Adaptive)
                .budget
                .unwrap()
                .depletion_at,
            None
        );
        for (hours, history) in [(48, 24), (30, 24), (80, 8), (80, 2)] {
            let p = plot(hours, history, 1, None, Mode::Adaptive);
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
    fn continuous_rest_can_reach_zero_while_repeated_low_use_gaps_only_dampen() {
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
                    credit_deadline: None,
                    credits: None,
                    boundary: false,
                });
                if hour >= 8 {
                    remaining -= 0.05;
                }
            }
            let advanced = weighted::fit(&Utc, &rows, win, now, opts).unwrap();
            let points = guide(&Utc, &rows, win, now, win.reset, remaining, opts, false);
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
            assert!(if offline {
                (0.3..0.99).contains(&ratio)
            } else {
                ratio < 0.05
            });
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
                credit_deadline: None,
                credits: None,
                boundary: false,
            })
            .collect();
        let opts = WeightedOptions {
            sigma_minutes: 5,
            ..Default::default()
        };
        let points = guide(&Utc, &rows, win, 26 * HOUR, 30 * HOUR, 84., opts, false);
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
                    credit_deadline: None,
                    credits: None,
                    boundary: false,
                });
                x -= if matches!(d % 7, 2 | 3) { 0.04 } else { 0.4 };
            }
        }
        let now = 2 * WEEK;
        let p = guide(
            &Utc,
            &rows,
            win,
            now,
            3 * WEEK,
            40.,
            Default::default(),
            false,
        );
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
            false,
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
                    credit_deadline: None,
                    credits: None,
                    boundary: false,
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
            let p = guide(&Utc, r, win, now, win.reset, 50., opts, false);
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
                    credit_deadline: None,
                    credits: None,
                    boundary: false,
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
        let p = guide(
            &Utc,
            &rows,
            win,
            now,
            win.reset,
            75.,
            Default::default(),
            false,
        );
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
                false,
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
