//! Local calendar evidence for the adaptive guide. Inferred breaks stay
//! separate from measured duration, consumption and recent pace.
use super::{HOUR, Sample, WEEK, WEEKLY_JITTER_MS, Window, weighted::COUNT};
use std::collections::BTreeMap;

pub(super) fn spent_credit(old: Option<u64>, new: Option<u64>) -> bool {
    old.zip(new).is_some_and(|(a, b)| a > b)
}

// Sorted, account-scoped input up to the forecast origin. Compare every reset
// to a fixed anchor, never to the preceding tick. Do not search past a scope
// change or a contradictory deadline inside the live week for a matching row.
pub(super) fn scope<'a>(rows: &[Sample<'a>], win: Window, plan: Option<&str>) -> Vec<Sample<'a>> {
    let mut anchor = win.reset;
    let mut out: Vec<Sample> = Vec::new();
    for &p in rows.iter().rev().filter(|p| p.window.id == win.id) {
        if out.last().is_some_and(|s| s.t == p.t) {
            continue;
        }
        if p.window.period != WEEK
            || plan.is_some_and(|v| p.plan != Some(v))
            || out.last().is_some_and(|s| s.plan != p.plan)
        {
            break;
        }
        let changed = p.window.reset.abs_diff(anchor) > WEEKLY_JITTER_MS;
        if changed && p.t >= win.start() {
            break;
        }
        if changed {
            anchor = p.window.reset;
        }
        if let Some(b) = out.last_mut() {
            b.boundary = changed
                || p.remaining < b.remaining
                || spent_credit(p.credits, b.credits)
                || p.t < anchor - WEEK
                || b.t > anchor;
        }
        out.push(p);
    }
    out.reverse();
    out
}

const SLOTS: usize = 7 * COUNT;
const HALF_LIFE_DAYS: f64 = 21.;

#[derive(Clone, Copy, Default)]
struct Bucket {
    hours: f64,
    used: f64,
}

#[derive(Default)]
pub(super) struct Calendar(BTreeMap<i32, Vec<Bucket>>);

impl Calendar {
    pub fn measured(&self, today: i32, half_life: f64) -> [f64; 24] {
        let mut measured = [0.; 24];
        for (&day, row) in &self.0 {
            let weight = (-(today - day) as f64 / half_life).exp2();
            for (i, b) in row.iter().enumerate() {
                measured[i / 12] += weight * b.hours;
            }
        }
        measured
    }
}

#[derive(Default, Clone, Copy)]
struct Estimate {
    rate: f64,
    trust: f64,
}

pub(super) struct Week(Vec<Estimate>);

#[derive(Default, Clone, Copy)]
struct Evidence {
    coverage: f64,
    quiet: f64,
}
pub(super) struct Recent(Vec<Evidence>);
impl Recent {
    // Recent and long-run profiles are smooth, but a single missing five-minute
    // slot can abruptly switch between them. Taper that blend over ±30 min,
    // on the local clock, before interpolating onto the forecast grid.
    fn tapered(slots: &[Evidence]) -> Self {
        const RADIUS: usize = 6;
        let mut out = vec![Evidence::default(); COUNT];
        for (i, value) in out.iter_mut().enumerate() {
            let mut total = 0.;
            for k in 0..=2 * RADIUS {
                let slot = slots[(i + COUNT + k - RADIUS) % COUNT];
                let weight = (RADIUS + 1 - k.abs_diff(RADIUS)) as f64;
                total += weight;
                value.coverage += weight * slot.coverage;
                value.quiet += weight * slot.coverage * slot.quiet;
            }
            // A gap is not evidence of rest. Never add a zero-consumption
            // override at a time with no supporting observations.
            value.quiet = if slots[i].coverage > 0. {
                value.quiet / value.coverage
            } else {
                0.
            };
            value.coverage /= total;
        }
        Self(out)
    }

    pub fn evidence(&self, hour: f64) -> (f64, f64) {
        let x = hour.rem_euclid(24.) * 12. - 0.5;
        let left = (x.floor() as i32).rem_euclid(COUNT as i32) as usize;
        let (a, b) = (self.0[left], self.0[(left + 1) % COUNT]);
        let lerp = |x0: f64, x1: f64| x0 + (x1 - x0) * (x - x.floor());
        (lerp(a.coverage, b.coverage), lerp(a.quiet, b.quiet))
    }
}

impl Week {
    pub fn blend(&self, day: i32, hour: f64, baseline: f64) -> f64 {
        let x = day.rem_euclid(7) as f64 * COUNT as f64 + hour.rem_euclid(24.) * 12. - 0.5;
        let left = (x.floor() as i32).rem_euclid(SLOTS as i32) as usize;
        let value = |e: Estimate| baseline + (e.rate - baseline) * e.trust;
        let a = value(self.0[left]);
        a + (value(self.0[(left + 1) % SLOTS]) - a) * (x - x.floor())
    }
}

impl Calendar {
    pub fn add(&mut self, day: i32, slot: usize, ms: i64, rate: f64) {
        let v = &mut self
            .0
            .entry(day)
            .or_insert_with(|| vec![Bucket::default(); COUNT])[slot];
        let hours = ms as f64 / HOUR as f64;
        v.hours += hours;
        v.used += rate * hours;
    }

    // The nearest three occurrences of each local time. An observed zero is
    // meaningful only inside a continuous quiet run. Taper over its shoulders
    // to avoid a hard step at either end. No samples means no override.
    pub fn recent(&self, today: i32, local_now: f64) -> Recent {
        let end = today as i64 * COUNT as i64 + (local_now.rem_euclid(24.) * 12.).floor() as i64;
        let mut slots = vec![Evidence::default(); COUNT];
        let bucket = |i: i64| {
            self.0
                .get(&(i.div_euclid(COUNT as i64) as i32))
                .map(|row| row[i.rem_euclid(COUNT as i64) as usize])
        };
        let mut run = 0;
        // A window with two quiet hours either side is enough to reach zero.
        // Keep the clock-time evidence local even across midnight.
        let mut quiet = vec![0usize; 3 * COUNT];
        for (offset, length) in quiet.iter_mut().enumerate() {
            let t = end - (3 * COUNT) as i64 + offset as i64;
            if bucket(t).is_some_and(|b| b.hours >= 0.99 / 12. && b.used == 0.) {
                run += 1;
            } else {
                run = 0;
            }
            *length = run;
        }
        run = 0;
        for (i, length) in quiet.into_iter().enumerate().rev() {
            let t = end - (3 * COUNT) as i64 + i as i64;
            run = if length == 0 { 0 } else { run + 1 };
            let slot = &mut slots[t.rem_euclid(COUNT as i64) as usize];
            if let Some(b) = bucket(t) {
                let coverage = (12. * b.hours).min(1.) * 0.25_f64.powi(2 - (i / COUNT) as i32);
                slot.coverage += coverage;
                slot.quiet += coverage * ((length.min(run) as f64 - 12.) / 12.).clamp(0., 1.);
            }
        }
        for v in &mut slots {
            if v.coverage > 0. {
                v.quiet /= v.coverage;
                v.coverage = v.coverage.min(1.);
            }
        }
        Recent::tapered(&slots)
    }

    pub fn group_coverage(&self) -> f64 {
        // One week before separating weekdays from weekends, full by week two.
        let days: f64 = self
            .0
            .values()
            .map(|row| (row.iter().map(|v| v.hours).sum::<f64>() / 24.).min(1.))
            .sum();
        ((days - 6.) / 8.).clamp(0., 1.)
    }

    pub fn fit(&self, today: i32, sigma: f64) -> Option<Week> {
        let first = *self.0.keys().next()?;
        if today - first < 21 {
            return None;
        }
        // Smooth across actual adjacent dates, including the Sunday/Monday
        // seam. Never wrap the end of one date back to its own beginning.
        let sigma = sigma.clamp(5., 360.);
        let radius = (3. * sigma / 5.).ceil() as usize;
        let kernel: Vec<f64> = (0..=2 * radius)
            .map(|i| (-0.5 * (i.abs_diff(radius) as f64 * 5. / sigma).powi(2)).exp())
            .collect();
        let full = kernel.iter().sum::<f64>() / 12.;
        let mut series = vec![Bucket::default(); (today - first) as usize * COUNT + 2 * radius];
        // Don't teach today's partial pattern to future weeks yet.
        for (&day, row) in self.0.range(..today) {
            let start = radius + (day - first) as usize * COUNT;
            series[start..start + COUNT].copy_from_slice(row);
        }
        let mut week = vec![Estimate::default(); SLOTS];
        for (slot, estimate) in week.iter_mut().enumerate() {
            let mut observations = [(0., 0.); 8];
            let mut n = 0;
            let mut day = today - 1 - (today - 1 - (slot / COUNT) as i32).rem_euclid(7);
            while day >= first && day >= today - 56 {
                let start = (day - first) as usize * COUNT + slot % COUNT;
                let mut sum = Bucket::default();
                for (b, k) in series[start..].iter().zip(&kernel) {
                    sum.hours += b.hours * k;
                    sum.used += b.used * k;
                }
                // A hole in the record is not evidence of a weekly break.
                if sum.hours >= 0.5 * full && series[start + radius].hours > 0. {
                    let decay = (-(today - day) as f64 / HALF_LIFE_DAYS).exp2();
                    observations[n] = (sum.used / sum.hours, decay * (sum.hours / full).min(1.));
                    n += 1;
                }
                day -= 7;
            }
            *estimate = robust(&observations[..n]);
        }
        Some(Week(week))
    }

    // Only compare periods actually observed today. A quiet morning without
    // expected activity, or a laptop that was off, shouldn't cancel the afternoon.
    pub fn today_factor(&self, today: i32, typical: f64, expected: impl Fn(f64) -> f64) -> f64 {
        let Some(row) = self.0.get(&today) else {
            return 1.;
        };
        let mut actual = Bucket::default();
        let mut target = 0.;
        for (i, v) in row.iter().enumerate().filter(|(_, v)| v.hours > 0.) {
            actual.hours += v.hours;
            actual.used += v.used;
            target += expected((i as f64 + 0.5) / 12.) * v.hours;
        }
        if actual.hours < 3. || target <= 0. || typical <= 0. {
            return 1.;
        }
        let evidence = ((target / typical - 2.) / 4.).clamp(0., 1.);
        let shortfall = (1. - actual.used / target).clamp(0., 1.);
        1. - 0.6 * evidence * shortfall
    }
}

// Compare the same local five-minute slot across distinct weeks. Cap an
// isolated holiday or surge at three median deviations. High dispersion
// keeps the broader day profile in control even with eight weeks of data.
fn robust(values: &[(f64, f64)]) -> Estimate {
    let n = values.len();
    if n < 3 {
        return Estimate::default();
    }
    let median = |xs: &mut [f64]| {
        xs.sort_unstable_by(f64::total_cmp);
        (xs[(n - 1) / 2] + xs[n / 2]) * 0.5
    };
    let mut scratch = [0.; 8];
    for (v, (rate, _)) in scratch.iter_mut().zip(values.iter()) {
        *v = *rate;
    }
    let center = median(&mut scratch[..n]);
    for v in &mut scratch[..n] {
        *v = (*v - center).abs();
    }
    let mad = median(&mut scratch[..n]);
    let limit = (3. * mad).max(0.25 * center);
    let mut sum = 0.;
    let mut weight = 0.;
    for &(v, w) in values.iter() {
        sum += v.clamp(center - limit, center + limit) * w;
        weight += w;
    }
    let stability = if center + mad > 0. {
        center / (center + 2. * mad)
    } else {
        // Several bursts alternating with zeros aren't a reliable weekly rest.
        let active = values.iter().filter(|(v, _)| *v > 0.).count();
        1. - active.saturating_sub(1) as f64 * 2. / n as f64
    };
    Estimate {
        rate: sum / weight,
        trust: stability * (n as f64 - 2.) / 6.,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_missing_slot_cannot_switch_profiles_or_create_a_rest_at_midnight() {
        let mut slots = [Evidence {
            coverage: 1.,
            quiet: 1.,
        }; COUNT];
        slots[0] = Evidence::default();
        let smooth = Recent::tapered(&slots);
        let (coverage, quiet) = smooth.evidence(0.5 / 12.);
        assert!(coverage > 0.8 && coverage < 1.);
        assert_eq!(quiet, 0.);
        assert_eq!(smooth.0[1].coverage, smooth.0[COUNT - 1].coverage);
        assert_eq!(smooth.evidence(12.), (1., 1.));
        assert_eq!(
            Recent::tapered(&[Evidence::default(); COUNT]).evidence(0.),
            (0., 0.)
        );
    }

    #[test]
    fn sparse_or_irregular_slots_cannot_override_a_stable_day() {
        let stats = |rates: &[f64]| robust(&rates.iter().map(|&v| (v, 1.)).collect::<Vec<_>>());
        assert_eq!(stats(&[1., 1.]).trust, 0.);
        let stable = stats(&[1.; 8]);
        let irregular = stats(&[0.1, 2., 0.1, 3., 0.2, 2., 0.1, 3.]);
        assert!(stats(&[1.; 3]).trust < stable.trust);
        assert!(irregular.trust < 0.5);
        assert_eq!(stable.trust, 1.);
        let holiday = stats(&[1., 1., 1., 1., 1., 1., 1., 0.]);
        assert!(holiday.rate > 0.95);
        let surge = stats(&[1., 1., 1., 1., 1., 1., 1., 50.]);
        assert!(surge.rate < 1.05);
    }

    #[test]
    fn missing_slots_and_offline_mornings_do_not_imply_a_holiday() {
        let mut calendar = Calendar::default();
        for d in 0..56 {
            for i in 120..180 {
                calendar.add(d, i, HOUR / 12, 2.);
            }
        }
        let week = calendar.fit(56, 90.).unwrap();
        assert_eq!(week.blend(56, 4., 1.), 1.);
        assert!((week.blend(56, 12., 1.) - 2.).abs() < 1e-8);
        assert_eq!(calendar.today_factor(56, 1., |_| 1.), 1.);
        for i in 0..72 {
            calendar.add(56, i, HOUR / 12, 0.);
        }
        assert_eq!(calendar.today_factor(56, 1., |_| 0.), 1.);
        assert!(calendar.today_factor(56, 1., |_| 1.) < 0.5);
    }
}
