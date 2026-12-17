//! Budget checks need only the origin. Habit comparisons require a paired
//! holdout and must not penalize a deliberate end-of-cycle spending target.
use super::*;

#[derive(Default)]
struct Allocation {
    count: usize,
    invalid: usize,
    max_error: f64,
    peak: f64,
    max_mean: f64,
}

impl Allocation {
    fn record(&mut self, p: &Observation, plot: &RatePlot) {
        self.count += 1;
        let target = plot.credit_target.unwrap_or(p.reset);
        let end = plot.budget.and_then(|b| b.depletion_at).unwrap_or(target);
        let at = |time: u64| (time - (p.reset - p.period)) as f64 / p.period as f64;
        let points = &plot.guide;
        if end <= p.time
            || end > target
            || target > p.reset
            || plot.reset_at != p.reset
            || !plot.total.is_finite()
            || plot.total < 0.
            || !plot.max.is_finite()
            || plot.max <= 0.
            || points.len() < 2
            || points
                .iter()
                .any(|[x, y]| !x.is_finite() || !y.is_finite() || *y < 0.)
            || points.windows(2).any(|pair| pair[0][0] > pair[1][0])
            || (points[0][0] as f64 - at(p.time)).abs() > 1e-6
            || (points.last().unwrap()[0] as f64 - at(end)).abs() > 1e-6
        {
            self.invalid += 1;
            return;
        }
        let left = 100. - p.used;
        self.max_error = self.max_error.max((plot.total - left).abs());
        self.peak = self.peak.max(
            points
                .iter()
                .map(|p| p[1] as f64 * plot.max)
                .fold(0., f64::max),
        );
        self.max_mean = self
            .max_mean
            .max(left * HOUR as f64 / (end - p.time) as f64);
    }

    fn report(&self) -> Value {
        let valid = self.count > self.invalid;
        json!({"n":self.count,"invalid":self.invalid,
            "maxAllocationErrorPp":valid.then_some(self.max_error),
            "maxPeakPpPerHour":valid.then_some(self.peak),
            "maxRequiredPpPerHour":valid.then_some(self.max_mean)})
    }
}

#[derive(Default)]
pub(super) struct Budgets {
    missing: usize,
    by_goal: BTreeMap<&'static str, Allocation>,
}

impl Budgets {
    pub(super) fn record(&mut self, p: &Observation, plot: Option<&RatePlot>) {
        let Some(plot) = plot else {
            self.missing += 1;
            return;
        };
        self.by_goal.entry(goal(plot)).or_default().record(p, plot);
    }
    pub(super) fn report(&self) -> Value {
        let goals: BTreeMap<_, _> = self.by_goal.iter().map(|(k, v)| (*k, v.report())).collect();
        json!({"missing":self.missing, "goals":goals})
    }
}

fn goal(plot: &RatePlot) -> &'static str {
    if plot.budget.is_some_and(|b| b.depletion_at.is_some()) {
        return if plot.credit_target.is_some() {
            "earlyCredit"
        } else {
            "earlyReset"
        };
    }
    let urgent = plot.budget.is_some_and(|b| b.pressure > 0.);
    match (plot.credit_target.is_some(), urgent) {
        (true, true) => "creditUrgent",
        (true, false) => "credit",
        (false, true) => "resetUrgent",
        (false, false) => "reset",
    }
}

#[derive(Default)]
struct Pair {
    actual: f64,
    advanced: Difference,
    adaptive: Difference,
}
impl Pair {
    fn record(&mut self, actual: f64, advanced: f64, adaptive: f64) {
        self.actual += actual;
        self.advanced.add(actual - advanced);
        self.adaptive.add(actual - adaptive);
    }
    fn report(&self) -> Value {
        let stats = |d: &Difference| json!({"meanAbsoluteGapPp":d.mean(d.absolute),"meanActualMinusBudgetPp":d.mean(d.sum)});
        json!({"n":self.adaptive.count,"meanActualPp":self.adaptive.mean(self.actual),
            "advanced":stats(&self.advanced),"adaptive":stats(&self.adaptive)})
    }
}

#[derive(Default)]
pub(super) struct Paired {
    continuous: usize,
    gapped: usize,
    capped: usize,
    until: u64,
    groups: BTreeMap<&'static str, Pair>,
}
impl Paired {
    pub(super) fn record(
        &mut self,
        samples: &[&Observation],
        i: usize,
        hit: &Match,
        plots: &[Option<RatePlot>; 3],
    ) {
        if hit.gapped {
            self.gapped += 1;
            return;
        }
        if hit.capped {
            self.capped += 1;
            return;
        }
        self.continuous += 1;
        let p = samples[i];
        let q = hit.end;
        let [_, Some(advanced), Some(adaptive)] = plots else {
            return;
        };
        let (Some(a), Some(b)) = (
            budget(advanced, p.period, q.time),
            budget(adaptive, p.period, q.time),
        ) else {
            return;
        };
        let used = q.used - p.used;
        let mut add = |key| self.groups.entry(key).or_default().record(used, a, b);
        let goal = goal(adaptive);
        add(goal);
        if goal != "reset" {
            return;
        }
        if p.time >= self.until {
            self.until = q.time;
            add("nonOverlapping");
        }
        if p.period == WEEK && p.time - (p.reset - p.period) < 48 * HOUR {
            add("first48h")
        }
        add(if used == 0. { "flat" } else { "active" });
        // Labels use outcomes for diagnostics only. Never pass them into predict().
        for j in (0..i).rev() {
            let r = samples[j];
            let next = samples[j + 1];
            if !same_cycle(p, r) || next.used < r.used || gap(r, next) || capped(r) || capped(next)
            {
                break;
            }
            if p.time - r.time >= HOUR {
                add(match (p.used == r.used, used == 0.) {
                    (true, true) => "stillFlat",
                    (true, false) => "resumed",
                    (false, true) => "stopped",
                    (false, false) => "continued",
                });
                break;
            }
        }
    }
    pub(super) fn report(&self) -> Value {
        let groups: BTreeMap<_, _> = self.groups.iter().map(|(k, v)| (*k, v.report())).collect();
        json!({"continuous":self.continuous,"gapped":self.gapped,"shortCapped":self.capped,"paired":groups})
    }
}
