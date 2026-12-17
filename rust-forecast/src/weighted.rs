//! Local-time, recency-weighted guidance adapted from Hanekit's Quota Deck PRs 14 and 18.
//! Split elapsed time before converting each midpoint to the local clock.
use super::{DAY, HOUR, Sample, Window, local_hour, pace};
use chrono::TimeZone;
use serde::{Deserialize, Serialize};

const SLOT: i64 = 5 * 60_000;
pub(super) const COUNT: usize = (DAY / SLOT) as usize;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WeightedOptions {
    pub credit_deadline: bool,
    pub deadline_minutes: u16,
    pub gap_factor: f64,
    pub rate_radius: u16,
    pub forecast_hours: Option<u16>,
    pub history_days: u8,
    pub sigma_minutes: u16,
    pub half_life_days: f64,
}

impl Default for WeightedOptions {
    fn default() -> Self {
        Self {
            credit_deadline: true,
            deadline_minutes: 60,
            gap_factor: 1.5,
            rate_radius: 30,
            forecast_hours: None,
            history_days: 14,
            sigma_minutes: 90,
            half_life_days: 3.,
        }
    }
}

pub(super) struct DailyProfile(Box<[f64; COUNT]>);

impl DailyProfile {
    // The samples describe slot centres, including the 23:57:30 / 00:02:30 seam.
    pub(super) fn at(&self, hour: f64) -> f64 {
        let x = hour.rem_euclid(24.) * 12. - 0.5;
        let left = (x.floor() as i32).rem_euclid(COUNT as i32) as usize;
        self.0[left] + (self.0[(left + 1) % COUNT] - self.0[left]) * (x - x.floor())
    }
}

pub(super) struct Slots {
    used: [f64; COUNT],
    hours: [f64; COUNT],
    pub observed: i64,
    pub dates: std::collections::BTreeSet<i32>,
}
impl Slots {
    fn new() -> Self {
        Self {
            used: [0.; COUNT],
            hours: [0.; COUNT],
            observed: 0,
            dates: Default::default(),
        }
    }
    fn add(&mut self, i: usize, used: f64, duration: f64, ms: i64, day: i32) {
        self.used[i] += used;
        self.hours[i] += duration;
        self.observed += ms;
        self.dates.insert(day);
    }
    pub fn mean(&self) -> f64 {
        self.used.iter().sum::<f64>() / self.hours.iter().sum::<f64>().max(1e-12)
    }
}
pub(super) struct Distribution {
    pub all: Slots,
    pub groups: [Slots; 2],
    pub recent_rate: Option<f64>,
    pub weekly_weight: f64,
    pub measured_mean: f64,
    pub intervals: super::sparse::Intervals,
    pub calendar: super::weekly::Calendar,
    pub recent_days: Option<Box<Slots>>,
}

pub(super) fn collect<T: TimeZone>(
    tz: &T,
    rows: &[Sample<'_>],
    win: Window<'_>,
    now: i64,
    opts: WeightedOptions,
    adaptive: bool,
) -> Option<Distribution> {
    let matching = || {
        rows.iter()
            .filter(|r| r.window.id == win.id && r.window.period == win.period && r.t <= now)
    };
    let latest = matching().next_back()?.t;
    let anchor = if adaptive { now } else { latest };
    let cutoff = anchor - i64::from(opts.history_days.clamp(1, 28)) * DAY;
    let mut recent_days = adaptive.then(|| Box::new(Slots::new()));
    let mut intervals = super::sparse::Intervals::default();
    let mut calendar = super::weekly::Calendar::default();
    let start = if adaptive {
        now - 8 * super::WEEK
    } else {
        cutoff
    };
    let half_life = opts.half_life_days.clamp(0.5, 14.) * DAY as f64;
    if !half_life.is_finite() {
        return None;
    }
    let mut all = Slots::new();
    let (mut measured_used, mut measured_hours) = (0., 0.);
    let mut groups = [Slots::new(), Slots::new()];
    let mut pace = pace::Pace::default();
    let gap = opts.gap_factor.clamp(1., 5.);
    // Adaptive weekly production input has already passed weekly::scope.
    let scoped_week = adaptive && win.period == super::WEEK;
    let rushes = if adaptive {
        pace::rushes(matching(), win, opts, gap, scoped_week)
    } else {
        Vec::new()
    };
    let mut rushes = rushes.into_iter().peekable();
    let mut iter = matching();
    let mut prev = iter.next()?;
    for current in iter {
        let prior = prev;
        prev = current;
        let dt = current.t - prior.t;
        if current.t <= start {
            continue;
        }
        let mut habit_weight = 1.;
        if adaptive {
            let usable = if scoped_week {
                pace::usable_in_segment(*prior, *current)
            } else {
                pace::usable(*prior, *current)
            };
            let valid = usable && pace::continuous(*prior, *current, gap);
            pace.observe(*prior, *current, now, win, valid);
            while rushes.peek().is_some_and(|r| r.end <= prior.t) {
                rushes.next();
            }
            if !valid {
                if scoped_week && prior.t >= cutoff && usable {
                    intervals.record(tz, *prior, *current);
                }
                continue;
            }
            if let Some(rush) = rushes.peek().filter(|r| r.start <= prior.t) {
                habit_weight = rush.scale;
            }
        } else if dt <= 0
            || dt as f64 > current.interval as f64 * gap
            || current.remaining > prior.remaining
            || current.window.reset.abs_diff(prior.window.reset) > 1000
        {
            continue;
        }
        let measured_delta = (prior.remaining - current.remaining) / dt as f64;
        let delta = measured_delta * habit_weight;
        let mut t = prior.t.max(start);
        while t < current.t {
            let end = ((t.div_euclid(SLOT) + 1) * SLOT).min(current.t);
            let end = if t < cutoff { end.min(cutoff) } else { end };
            let mid = t as f64 + (end - t) as f64 / 2.;
            let local = local_hour(tz, mid / HOUR as f64).rem_euclid(24.);
            let i = (local * 12.) as usize % COUNT;
            let day = if adaptive {
                super::ord(super::date(tz, mid)?)
            } else {
                0
            };
            if adaptive {
                calendar.add(day, i, end - t, delta * HOUR as f64);
                if t < cutoff {
                    t = end;
                    continue;
                }
            }
            let weighted = (end - t) as f64 * ((mid - latest as f64) / half_life).exp2();
            let duration = weighted / HOUR as f64;
            all.add(i, delta * weighted, duration, end - t, day);
            measured_used += measured_delta * weighted;
            measured_hours += duration;
            if adaptive {
                groups[super::weekend(day) as usize].add(
                    i,
                    delta * weighted,
                    duration,
                    end - t,
                    day,
                );
                // Separate clock-time template for the next day. The most
                // recent occurrence weighs four times as much as yesterday's.
                if let Some(days) = &mut recent_days {
                    let ms = (end - t.max(now - 3 * DAY)).max(0);
                    if ms > 0 {
                        let w = ms as f64 * ((mid - now as f64) / (12 * HOUR) as f64).exp2();
                        days.add(i, delta * w, w / HOUR as f64, ms, day);
                    }
                }
            }
            t = end;
        }
    }
    Some(Distribution {
        all,
        groups,
        calendar,
        intervals,
        recent_days,
        recent_rate: pace.rate(*prev, now, gap),
        weekly_weight: pace.weekly_weight(),
        measured_mean: measured_used / measured_hours.max(1e-12),
    })
}

pub(super) fn fit<T: TimeZone>(
    tz: &T,
    rows: &[Sample<'_>],
    win: Window<'_>,
    now: i64,
    opts: WeightedOptions,
) -> Option<DailyProfile> {
    let data = collect(tz, rows, win, now, opts, false)?;
    // A single measured decline already supports a profile. The duration
    // still weights the fit, but is not an eligibility threshold (upstream #18).
    (data.all.mean() > 0.).then(|| smooth(&data.all, opts.sigma_minutes.into(), false))
}

pub(super) fn smooth(data: &Slots, sigma: f64, soften_sparse: bool) -> DailyProfile {
    let Slots { used, hours, .. } = data;
    let mean = data.mean();
    let sigma = sigma.clamp(5., 360.);
    let kernel: [f64; COUNT] = std::array::from_fn(|i| {
        let distance = i.min(COUNT - i) as f64 * 5.;
        (-0.5 * (distance / sigma).powi(2)).exp()
    });
    let mut profile = Box::new([0.; COUNT]);
    for (i, slot) in profile.iter_mut().enumerate() {
        let (mut amount, mut duration) = (0., 0.);
        for j in 0..COUNT {
            let weight = kernel[i.abs_diff(j)];
            amount += used[j] * weight;
            duration += hours[j] * weight;
        }
        *slot = if soften_sparse {
            // In the Gaussian tail, even a single distant decrement can
            // dominate amount / duration. Below one effective slot, fade
            // the local deviation back to the observed mean.
            let slot_hours = SLOT as f64 / HOUR as f64;
            let prior = (slot_hours - duration).max(0.);
            (amount + prior * mean) / (duration + prior)
        } else if duration > 1e-8 {
            amount / duration
        } else {
            mean
        };
    }
    DailyProfile(profile)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Profile, WEEK, area, project};
    use chrono::Utc;

    #[test]
    fn an_isolated_drop_does_not_define_unobserved_hours() {
        let mut data = Slots::new();
        data.add(0, 1., 1. / 12., SLOT, 0);
        data.add(144, 0., 1. / 12., SLOT, 0);
        let profile = smooth(&data, 90., true);
        assert!(profile.at(0.) > 11.);
        assert!(profile.at(12.) < 0.1);
        assert!((profile.at(5.) - data.mean()).abs() < 0.1);
        assert!(smooth(&data, 90., false).at(5.) > 10.);
    }

    #[test]
    fn short_history_needs_a_measured_decline_but_no_minimum_day() {
        let win = Window {
            id: "secondary_window",
            period: WEEK,
            reset: WEEK,
        };
        let sample = |t, remaining| Sample {
            t,
            remaining,
            window: win,
            interval: SLOT,
            plan: None,
            capped: false,
            credit_deadline: None,
            credits: None,
            boundary: false,
        };
        let profile = |rows: &[Sample<'_>]| fit(&Utc, rows, win, DAY + HOUR, Default::default());
        let first = sample(0, 99.);
        let second = sample(SLOT, 98.);
        assert!(profile(&[first]).is_none());
        assert!(profile(&[first, sample(SLOT, 99.)]).is_none());
        assert!(profile(&[first, sample(SLOT, 100.)]).is_none());
        assert!(profile(&[first, sample(DAY, 80.)]).is_none());
        let mut reset = second;
        reset.window.reset += 2000;
        assert!(profile(&[first, reset]).is_none());
        let rows = [first, second, sample(DAY + HOUR, 40.)];
        for n in [2, 3] {
            let shape = profile(&rows[..n]).unwrap();
            assert!(shape.0.iter().all(|v| (v - 12.).abs() < 1e-9));
        }
    }

    #[test]
    fn weights_observed_time_and_wraps_at_local_midnight() {
        let win = Window {
            id: "secondary_window",
            period: WEEK,
            reset: WEEK,
        };
        let sample = |t, remaining| Sample {
            t,
            remaining,
            window: win,
            interval: HOUR,
            plan: None,
            capped: false,
            credit_deadline: None,
            credits: None,
            boundary: false,
        };
        let rows = [
            sample(0, 100.),
            sample(HOUR, 99.),
            sample(12 * HOUR, 70.),
            sample(13 * HOUR, 70.),
            sample(DAY, 60.),
            sample(DAY + HOUR, 57.),
        ];
        let opts = WeightedOptions {
            half_life_days: 1.,
            ..Default::default()
        };
        let continuous: Vec<_> = (0..=24)
            .map(|i| sample(i * HOUR, 100. - i as f64))
            .collect();
        assert!(fit(&Utc, &continuous, win, DAY, opts).is_some());
        let profile = fit(&Utc, &rows, win, DAY + HOUR, opts).unwrap();
        assert!((profile.at(0.5) - 7. / 3.).abs() < 1e-6);
        assert!(profile.at(12.5) < 0.001);
        assert!((profile.at(23.99999) - profile.at(0.00001)).abs() < 0.001);
        let points = project(
            &Utc,
            Some(Profile::Weighted(profile)),
            DAY + HOUR,
            WEEK,
            57.,
        );
        assert!((area(&points) - 57.).abs() < 1e-8);
        let partial = fit(&Utc, &rows, win, 13 * HOUR, opts).unwrap();
        assert!(partial.at(0.5) > partial.at(12.5));
        // Across an offline gap or a reset, no observed drop is available.
        let mut reset = sample(DAY + HOUR, 30.);
        reset.window.reset += 2000;
        assert!(fit(&Utc, &[rows[0], rows[4], reset], win, DAY + HOUR, opts).is_none());
    }
}
