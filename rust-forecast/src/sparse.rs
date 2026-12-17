//! One equation per eligible gap. Coefficients are local clock-hour overlaps,
//! not invented samples. A fixed interval cannot identify a peak inside it.
use super::{DAY, HOUR, Sample, date, local_hour, ord};
use chrono::TimeZone;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Intervals(Vec<Interval>);

struct Interval {
    day: i32,
    hours: [f64; 24],
    duration: f64,
    used: f64,
}

fn overlap<T: TimeZone>(tz: &T, mut t: i64, until: i64) -> [f64; 24] {
    let mut h = [0.; 24];
    // Quarter-hour boundaries also cover current half/quarter-hour offsets.
    let step = HOUR / 4;
    while t < until {
        let end = ((t.div_euclid(step) + 1) * step).min(until);
        let hour = local_hour(tz, (t + end) as f64 / (2. * HOUR as f64));
        h[hour.rem_euclid(24.) as usize] += (end - t) as f64 / HOUR as f64;
        t = end;
    }
    h
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Shape([f64; 24]);

impl Shape {
    pub fn at(&self, h: f64) -> f64 {
        let x = (h - 0.5).rem_euclid(24.);
        let i = x as usize;
        self.0[i] + (self.0[(i + 1) % 24] - self.0[i]) * x.fract()
    }
    pub fn integral<T: TimeZone>(&self, tz: &T, start: i64, end: i64) -> f64 {
        let h = overlap(tz, start, end);
        h.iter().zip(self.0).map(|(a, b)| a * b).sum()
    }
}

impl Intervals {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn record<T: TimeZone>(&mut self, tz: &T, a: Sample, b: Sample) {
        let dt = b.t - a.t;
        // A whole day carries no information about *which* hours were quiet.
        if a.remaining == 100. || !(HOUR..DAY).contains(&dt) {
            return;
        }
        if let Some(d) = date(tz, a.t as f64) {
            self.0.push(Interval {
                day: ord(d),
                hours: overlap(tz, a.t, b.t),
                duration: dt as f64 / HOUR as f64,
                used: a.remaining - b.remaining,
            });
        }
    }
    pub fn fit(
        &self,
        today: i32,
        half_life: f64,
        observed: f64,
        measured: [f64; 24],
    ) -> Option<Shape> {
        if self.0.len() < 2 {
            return None;
        }
        let mut days = BTreeMap::<i32, (f64, f64, [[f64; 24]; 2])>::new();
        let (mut used, mut hours) = (0., 0.);
        for p in &self.0 {
            let d = days.entry(p.day).or_default();
            d.0 += p.used;
            d.1 += p.duration;
            // An active bracket at the same time cannot corroborate a
            // solitary near-flat one, or vice versa.
            let quiet = p.used <= 1. && p.used * 4. <= p.duration;
            for (x, h) in d.2[quiet as usize].iter_mut().zip(p.hours) {
                *x += h;
            }
            used += p.used;
            hours += p.duration;
        }
        if days.len() < 2 {
            return None;
        }
        let mean = if observed > 0. {
            observed
        } else {
            used / hours
        };
        if mean <= 0. {
            return None;
        }
        let decay = |day: i32| (-(today - day) as f64 / half_life).exp2();
        // Regularize toward an unchanged profile. Measured activity is
        // stronger evidence than an overlapping interval total.
        let mut matrix = [[0.; 24]; 24];
        let mut rhs = [0.; 24];
        for p in &self.0 {
            let (amount, span, _) = days[&p.day];
            // Shrink each date's intensity toward the overall rate. One
            // rounded point is less informative over a short interval.
            let scale = (amount + 24. * mean) / (span + 24.);
            let w = decay(p.day) / (p.duration + 1. / scale);
            for (i, &h) in p.hours.iter().enumerate().filter(|(_, h)| **h > 0.) {
                rhs[i] += w * h * (p.used / scale - p.duration);
                for (j, &other) in p.hours.iter().enumerate() {
                    matrix[i][j] += w * h * other;
                }
            }
        }
        // Bounded, diagonally preconditioned gradient steps on the normal
        // equations. Equal columns get equal corrections. All passes solve
        // the same system; they do not add observations.
        let prior = measured.map(|v| 1. + 2. * v);
        let norm: [f64; 24] = std::array::from_fn(|i| prior[i] + matrix[i].iter().sum::<f64>());
        let mut change = [0.; 24];
        for _ in 0..12 {
            change = std::array::from_fn(|i| {
                let fitted = matrix[i]
                    .iter()
                    .zip(change)
                    .map(|(x, c)| x * c)
                    .sum::<f64>();
                (change[i] + (rhs[i] - fitted - prior[i] * change[i]) / norm[i]).max(-1.)
            });
        }
        let mut shape = [1.; 24];
        let mut repeated = false;
        for i in 0..24 {
            let mut sum = 0.;
            let mut best = [0_f64; 2];
            for (&day, (_, _, coverage)) in &days {
                for (peak, slots) in best.iter_mut().zip(coverage) {
                    let weight = slots[i].min(1.) * decay(day);
                    *peak = peak.max(weight);
                    sum += weight;
                }
            }
            let repeat = sum - best[0] - best[1];
            if repeat > 1e-9 {
                repeated = true;
                shape[i] += change[i] * repeat / sum;
            }
        }
        repeated.then_some(Shape(shape))
    }
}
