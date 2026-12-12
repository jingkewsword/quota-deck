//! Local-time, recency-weighted guidance adapted from Hanekit's Quota Deck PR 14.
//! Split elapsed time before converting each midpoint to the local clock.
use super::{DAY, HOUR, Sample, Window, local_hour};
use chrono::TimeZone;
use serde::{Deserialize, Serialize};

const SLOT: i64 = 5 * 60_000;
const COUNT: usize = (DAY / SLOT) as usize;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WeightedOptions {
    pub enabled: bool,
    pub history_days: u8,
    pub sigma_minutes: u16,
    pub half_life_days: f64,
}

impl Default for WeightedOptions {
    fn default() -> Self {
        Self {
            enabled: false,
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

pub(super) fn fit<T: TimeZone>(
    tz: &T,
    rows: &[Sample<'_>],
    win: Window<'_>,
    now: i64,
    opts: WeightedOptions,
) -> Option<DailyProfile> {
    let matching = || {
        rows.iter()
            .filter(|r| r.window.id == win.id && r.window.period == win.period && r.t <= now)
    };
    let latest = matching().next_back()?.t;
    if latest - matching().next()?.t < DAY {
        return None;
    }
    let cutoff = latest - i64::from(opts.history_days.clamp(1, 28)) * DAY;
    let half_life = opts.half_life_days.clamp(0.5, 14.) * DAY as f64;
    if !half_life.is_finite() {
        return None;
    }
    let mut used = [0.; COUNT];
    let mut hours = [0.; COUNT];
    let mut iter = matching();
    let mut prev = iter.next()?;
    for current in iter {
        let prior = prev;
        prev = current;
        let dt = current.t - prior.t;
        if current.t <= cutoff
            || dt <= 0
            || dt > current.interval * 3 / 2
            || current.remaining > prior.remaining
            || current.window.reset.abs_diff(prior.window.reset) > 1000
        {
            continue;
        }
        let mut t = prior.t.max(cutoff);
        while t < current.t {
            let end = ((t.div_euclid(SLOT) + 1) * SLOT).min(current.t);
            let mid = t as f64 + (end - t) as f64 / 2.;
            let local = local_hour(tz, mid / HOUR as f64).rem_euclid(24.);
            let i = (local * 12.) as usize % COUNT;
            let weighted = (end - t) as f64 * ((mid - latest as f64) / half_life).exp2();
            used[i] += (prior.remaining - current.remaining) * weighted / dt as f64;
            hours[i] += weighted / HOUR as f64;
            t = end;
        }
    }
    let total: f64 = used.iter().sum();
    if total <= 0. {
        return None;
    }
    let mean = total / hours.iter().sum::<f64>();
    let sigma = f64::from(opts.sigma_minutes.clamp(5, 360));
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
        *slot = if duration > 1e-8 {
            amount / duration
        } else {
            mean
        };
    }
    Some(DailyProfile(profile))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Profile, WEEK, area, project};
    use chrono::Utc;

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
        assert!(fit(&Utc, &rows, win, 13 * HOUR, opts).is_none());
        // Across an offline gap or a reset, no observed drop is available.
        let mut reset = sample(DAY + HOUR, 30.);
        reset.window.reset += 2000;
        assert!(fit(&Utc, &[rows[0], rows[4], reset], win, DAY + HOUR, opts).is_none());
    }
}
