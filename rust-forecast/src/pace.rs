//! Keep the current session separate from the clock-time habit model.
//! Input is scoped to one plan/window and sorted up to the forecast origin.
use super::{HOUR, Sample, WEEK, WEEKLY_JITTER_MS, WeightedOptions, Window, adaptive::pressure};

fn tolerance(win: Window) -> u64 {
    if win.period == WEEK {
        WEEKLY_JITTER_MS
    } else {
        1000
    }
}

#[derive(Default)]
struct Spend {
    elapsed: i64,
    used: f64,
    declines: usize,
}
impl Spend {
    fn add(&mut self, dt: i64, per_ms: f64) {
        if dt > 0 {
            self.elapsed += dt;
            self.used += per_ms * dt as f64;
            self.declines += usize::from(per_ms > 0.);
        }
    }
    fn rate(&self) -> f64 {
        self.used * HOUR as f64 / self.elapsed as f64
    }
}

#[derive(Default)]
pub(super) struct Pace {
    hour: Spend,
    quarter: Spend,
}

impl Pace {
    pub fn observe(&mut self, a: Sample, b: Sample, now: i64, win: Window, valid: bool) {
        if b.t <= now - HOUR {
            return;
        }
        // Never transfer momentum across a reset, a refill, a gap, or an expired credit.
        if !valid
            || b.window.reset.abs_diff(win.reset) > tolerance(win)
            || a.credit_deadline.is_some_and(|end| end <= now)
        {
            *self = Self::default();
            return;
        }
        let dt = b.t - a.t;
        let rate = (a.remaining - b.remaining) / dt as f64;
        self.hour.add(b.t - a.t.max(now - HOUR), rate);
        // Long polling intervals cannot locate a burst within the last quarter hour.
        if dt <= HOUR / 4 {
            self.quarter.add(b.t - a.t.max(now - HOUR / 4), rate);
        }
    }

    // A single integer step (or none) in the hour says little about
    // activity between polls. Keep a modest response to that evidence.
    pub fn weekly_weight(&self) -> f64 {
        if self.hour.used <= 1. && self.hour.declines <= 1 {
            0.25
        } else {
            0.8
        }
    }

    pub fn rate(&self, last: Sample, now: i64, gap: f64) -> Option<f64> {
        if (now - last.t) as f64 > last.interval as f64 * gap {
            return None;
        }
        let hour = (self.hour.elapsed >= HOUR / 2).then(|| self.hour.rate());
        if self.quarter.elapsed < HOUR / 6 {
            return hour;
        }
        let fast = self.quarter.rate();
        // A single percentage step can be rounding. Require another drop to
        // give a restart full weight. A measured pause can damp a stale high.
        let weight = match self.quarter.declines {
            0 if self.quarter.elapsed == HOUR / 4 => 1.,
            1 => 0.35,
            _ => 0.75,
        };
        match hour {
            Some(slow) => Some(slow + (fast - slow) * weight),
            None if self.quarter.declines >= 2 => Some(fast),
            None => None,
        }
    }
}

pub(super) fn continuous(a: Sample, b: Sample, gap: f64) -> bool {
    (b.t - a.t) as f64 <= b.interval as f64 * gap
}

pub(super) fn usable(a: Sample, b: Sample) -> bool {
    usable_in_segment(a, b) && a.window.reset.abs_diff(b.window.reset) <= tolerance(a.window)
}

// Only for rows whose window membership was already checked against a fixed
// anchor. This still rejects actual discontinuities in the observed balance.
pub(super) fn usable_in_segment(a: Sample, b: Sample) -> bool {
    b.t > a.t
        && !b.boundary
        && a.remaining > 0.
        && !a.capped
        && !b.capped
        && b.remaining <= a.remaining
        && a.window.id == b.window.id
        && a.window.period == b.window.period
        && (a.window.period != WEEK
            || (a.plan == b.plan
                && b.remaining > 0.
                && !super::weekly::spent_credit(a.credits, b.credits)))
}

// One hour measured back from the deadline. Spread the allowance across
// observed declines, so the learning limit is independent of polling frequency.
#[derive(Default)]
struct Bucket {
    start: i64,
    end: i64,
    target: i64,
    used: f64,
}
impl Bucket {
    fn finish(&self, period: i64, rushes: &mut Vec<Rush>) {
        // Two hours' pro-rata allocation plus one point for integer metering.
        // This threshold never clips the guide or the measured series.
        let threshold = 1. + 2. * 100. * HOUR as f64 / period as f64;
        if self.used > threshold {
            // Keep the event visible in the habit profile. The learned drop
            // joins the identity with slope one and approaches 2 * threshold.
            let ratio = threshold / self.used;
            rushes.push(Rush {
                start: self.start,
                end: self.end,
                scale: ratio * (2. - ratio),
            });
        }
    }
}

pub(super) struct Rush {
    pub start: i64,
    pub end: i64,
    pub scale: f64,
}

pub(super) fn rushes<'a>(
    mut samples: impl Iterator<Item = &'a Sample<'a>>,
    win: Window,
    opts: WeightedOptions,
    gap: f64,
    scoped_week: bool,
) -> Vec<Rush> {
    let mut out = Vec::new();
    let Some(mut previous) = samples.next() else {
        return out;
    };
    let mut bucket = Bucket::default();
    for current in samples {
        let a = *previous;
        previous = current;
        let usable = if scoped_week {
            usable_in_segment(a, *current)
        } else {
            usable(a, *current)
        };
        if !usable || !continuous(a, *current, gap) {
            continue;
        }
        let deadline = a.credit_deadline.unwrap_or(a.window.reset);
        if pressure(win.period, deadline - a.t, opts) <= 0. {
            continue;
        }
        let until = (deadline - a.t).max(1);
        let target = deadline - (until - 1) / HOUR * HOUR;
        if bucket.end != a.t || bucket.target.abs_diff(target) > tolerance(win) {
            bucket.finish(win.period, &mut out);
            bucket = Bucket {
                start: a.t,
                target,
                ..Default::default()
            };
        }
        bucket.end = current.t;
        bucket.used += a.remaining - current.remaining;
    }
    bucket.finish(win.period, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Mode, WEEK, adaptive, area, calculate_in, weighted};
    use chrono::Utc;
    use serde_json::json;

    fn week(reset: i64) -> Window<'static> {
        Window {
            id: "primary_window",
            period: WEEK,
            reset,
        }
    }
    fn row(t: i64, remaining: f64) -> Sample<'static> {
        Sample {
            t,
            remaining,
            interval: HOUR / 12,
            window: week(2 * WEEK),
            capped: false,
            plan: None,
            credit_deadline: None,
            credits: None,
            boundary: false,
        }
    }

    #[test]
    fn sprint_is_live_but_only_bounded_activity_survives_the_deadline() {
        for coupon in [false, true] {
            let end = if coupon { WEEK + 24 * HOUR } else { 2 * WEEK };
            let mut rows: Vec<_> = (0..=12)
                .map(|i| {
                    let mut s = row(end - HOUR + i * HOUR / 12, 80. - i as f64 * 3.);
                    if coupon && i < 12 {
                        s.credit_deadline = Some(end)
                    }
                    s
                })
                .collect();
            let collect = |rows: &[Sample], win, now| {
                weighted::collect(&Utc, rows, win, now, Default::default(), true).unwrap()
            };
            let during = collect(&rows[..11], week(2 * WEEK), rows[10].t);
            assert!((during.recent_rate.unwrap() - 36.).abs() < 1e-6);
            assert!(during.all.mean() < 5.2);
            let next = week(end + WEEK);
            let mut fresh = row(end + HOUR / 12, 100.);
            fresh.window = next;
            rows.push(fresh);
            let after = collect(&rows, next, fresh.t);
            assert_eq!(after.recent_rate, None);
            assert_eq!(after.all.observed, HOUR);
            assert!((4.0..4.4).contains(&after.all.mean()));
            assert!((4.0..4.4).contains(&after.recent_days.unwrap().mean()));
            assert_eq!(after.calendar.group_coverage(), 0.);
            let guide = adaptive::guide(
                &Utc,
                &rows,
                next,
                fresh.t,
                next.reset,
                100.,
                Default::default(),
                false,
            );
            assert!((area(&guide) - 100.).abs() < 1e-6);
            assert!(guide.iter().all(|p| (p.1 - guide[0].1).abs() < 1e-8));
            // Advanced still sees the original activity.
            assert!(weighted::fit(&Utc, &rows, next, fresh.t, Default::default()).is_some());
        }
    }

    #[test]
    fn a_single_credit_sprint_does_not_set_the_next_two_days_peak() {
        let expiry = WEEK + 2 * crate::DAY;
        let now = expiry + HOUR / 12;
        let win = week(expiry + WEEK);
        let mut rows = Vec::new();
        let mut left = 100.;
        for i in 0..=48 * 12 {
            let t = WEEK + i * HOUR / 12;
            let mut s = row(t, left);
            s.credit_deadline = (t < expiry).then_some(expiry);
            rows.push(s);
            left -= if t >= expiry - HOUR { 3. } else { 0.04 };
        }
        let mut fresh = row(now, 100.);
        fresh.window = win;
        rows.push(fresh);
        let future = |history: &[Sample]| {
            adaptive::guide(
                &Utc,
                history,
                win,
                now,
                win.reset,
                100.,
                Default::default(),
                false,
            )
        };
        let protected = future(&rows);
        for s in &mut rows {
            s.credit_deadline = None
        }
        let ordinary = future(&rows);
        for day in [1, 2] {
            let t = (expiry + day * crate::DAY - HOUR / 2) as f64;
            let at = |curve: &[crate::Point]| curve.iter().find(|p| p.0 >= t).unwrap().1;
            assert!(at(&protected) < at(&ordinary) * 0.6);
        }
        assert!((area(&protected) - 100.).abs() < 1e-8);
    }

    #[test]
    fn regular_use_is_kept_and_real_restarts_get_a_fast_response() {
        let now = 2 * WEEK - HOUR;
        let mut rows: Vec<_> = (0..=12)
            .map(|i| row(now - HOUR + i * HOUR / 12, 90.))
            .collect();
        rows[11].remaining = 89.5;
        rows[12].remaining = 89.;
        let collect = |rows: &[Sample], time| {
            weighted::collect(&Utc, rows, week(2 * WEEK), time, Default::default(), true).unwrap()
        };
        let d = collect(&rows, now);
        assert_eq!(d.all.observed, HOUR);
        assert!(d.recent_rate.unwrap() > 1.);
        let mut single = rows.clone();
        single[11].remaining = 90.;
        let quantized = collect(&single, now);
        assert!(quantized.recent_rate.unwrap() < d.recent_rate.unwrap());
        assert!(quantized.weekly_weight < d.weekly_weight);
        assert!(collect(&rows, now + HOUR / 2).recent_rate.is_none());
        for i in 1..=3 {
            rows.push(row(now + i * HOUR / 12, 89.));
        }
        assert_eq!(collect(&rows, now + HOUR / 4).recent_rate, Some(0.));
        rows.last_mut().unwrap().remaining = 100.;
        assert!(collect(&rows, now + HOUR / 4).recent_rate.is_none());
    }

    #[test]
    fn historical_credit_dates_only_affect_adaptive_and_never_move_the_live_reset() {
        let now = WEEK + 2 * HOUR;
        let expiry = now - HOUR;
        let reset = 2 * WEEK;
        let meter = |used: i64| json!({"id":"primary_window","periodMs":WEEK,"resetAt":reset,"usedPercent":used});
        let history:Vec<_>=(0..=12).map(|i|json!({
            "timestampMs":WEEK+i*HOUR/12,"provider":"codex","sampleIntervalMs":HOUR/12,
            "data":{"windows":[meter(i*3)],"credits":1,"creditExpiries":[chrono::DateTime::from_timestamp_millis(expiry).unwrap().to_rfc3339()]}
        })).collect();
        let mut s = json!({"history":history,"providers":{"codex":{"dataAt":now,"data":{"windows":[meter(36)]}}}});
        let plot = |v: &serde_json::Value, mode| {
            calculate_in(v, mode, now as u64, &Utc).unwrap().remove(0)
        };
        let with = plot(&s, Mode::Adaptive);
        assert_eq!(with.credit_target, None);
        assert_eq!(with.reset_at, reset as u64);
        assert!(
            with.guide
                .iter()
                .all(|p| (p[1] - with.guide[0][1]).abs() < 1e-6)
        );
        let advanced = plot(&s, Mode::Advanced);
        let daily = plot(&s, Mode::Daily);
        for r in s["history"].as_array_mut().unwrap() {
            r["data"]["credits"] = json!(0);
        }
        assert_eq!(advanced.guide, plot(&s, Mode::Advanced).guide);
        assert_eq!(daily.guide, plot(&s, Mode::Daily).guide);
        // Without coupon evidence an ordinary burst is retained.
        let obs = crate::Observations::codex(&s);
        let samples = crate::samples(&obs, true, now);
        assert!(rushes(samples.iter(), week(reset), Default::default(), 1.5, false).is_empty());
    }
}
