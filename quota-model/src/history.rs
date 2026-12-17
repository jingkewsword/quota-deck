//! Shared validation and segmentation for balance and consumption charts.
use crate::Meter;
use crate::observation::Observation;
use serde_json::Value;

mod codex;
pub use codex::{CodexBalance, CycleMarker};

#[derive(Clone, Copy)]
pub struct Sample {
    pub time: u64,
    pub remaining: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BalanceEvent {
    Scheduled { due: u64 },
    EarlyCycle,
    NewCycle,
    InCycleReset,
    Restored,
    Rise,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BreakKind {
    Gap,
    Event { event: BalanceEvent, gap: bool },
}

#[derive(Clone, Copy)]
pub struct Break {
    pub from: Sample,
    pub to: Sample,
    pub kind: BreakKind,
}

#[derive(Default)]
pub struct History {
    pub runs: Vec<Vec<Sample>>,
    pub breaks: Vec<Break>,
    /// Codex chart rendering only; accounting and forecasts keep measured runs.
    pub codex_balance: Option<CodexBalance>,
}

pub const WEEK: u64 = 168 * 3_600_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: u64,
    pub end: u64,
    pub previous: bool,
}

impl Span {
    pub fn for_meter(meter: &Meter, previous: bool) -> Option<Self> {
        let reset = meter.reset_at?;
        let period = meter.period_ms.filter(|period| *period > 0)?;
        let current_start = reset.checked_sub(period)?;
        if previous {
            Some(Self {
                start: current_start.checked_sub(WEEK)?,
                end: current_start,
                previous,
            })
        } else {
            Some(Self {
                start: current_start,
                end: reset,
                previous,
            })
        }
    }

    pub fn duration(self) -> u64 {
        self.end - self.start
    }
    pub fn x(self, time: u64) -> f32 {
        ((time - self.start) as f64 / self.duration() as f64) as f32
    }
}

pub fn series(rows: &[Value], meter: &Meter, codex_only: bool) -> History {
    let Some(span) = Span::for_meter(meter, false) else {
        return History::default();
    };
    series_in(rows, meter, codex_only, span)
}

pub fn series_in(rows: &[Value], meter: &Meter, codex_only: bool, span: Span) -> History {
    use crate::observation::{Observations, Source};
    let input = Observations::parse(
        rows,
        if codex_only {
            Source::Codex
        } else {
            Source::Custom
        },
        std::slice::from_ref(meter),
    );
    if codex_only && meter.period_ms.is_some_and(|p| p > WEEK) {
        return History::default();
    }
    analyze(&input, meter, span)
}

pub fn analyze(input: &crate::observation::Observations, meter: &Meter, span: Span) -> History {
    analyze_with_gap(input, meter, span, 1.5)
}

pub fn analyze_with_gap(
    input: &crate::observation::Observations,
    meter: &Meter,
    span: Span,
    gap_factor: f64,
) -> History {
    let (Some(id), Some(period), Some(_)) = (meter.id.as_deref(), meter.period_ms, meter.reset_at)
    else {
        return History::default();
    };
    // Keep one predecessor for a cycle change at the left edge. It must never
    // become a chart sample or contribute to this span's consumption.
    let mut prior: Option<&Observation> = None;
    let mut samples = Vec::new();
    for p in input.window(id, period) {
        if p.time < span.start {
            if prior.is_none_or(|old| old.time <= p.time) {
                prior = Some(p);
            }
        } else if p.time < span.end || (!span.previous && p.time == span.end) {
            samples.push(p);
        }
    }
    samples.sort_by_key(|p| p.time);
    let mut result = History::default();
    let mut previous: Option<&Observation> = None;
    for p in samples {
        let limit = (p.interval as f64 * gap_factor.clamp(1., 5.)) as u64;
        let continuous = previous.is_some_and(|old| {
            old.plan == p.plan
                && p.time > old.time
                && p.time - old.time <= limit
                && p.reset.abs_diff(old.reset) <= 1_000
                && p.used >= old.used
        });
        if !continuous {
            if let Some(old) = previous
                .or(prior)
                .filter(|old| old.time < p.time && old.plan == p.plan)
            {
                let gap = p.time - old.time > limit;
                if let Some(kind) = classify_break(old, p, gap, previous.is_some()) {
                    result.breaks.push(Break {
                        from: sample(old),
                        to: sample(p),
                        kind,
                    });
                }
            }
            result.runs.push(Vec::new());
        }
        if let Some(run) = result.runs.last_mut() {
            run.push(sample(p));
        }
        previous = Some(p);
    }
    if input.is_codex() {
        result.codex_balance = Some(codex::balance(input, id, period, span, gap_factor));
    }
    result
}

fn sample(p: &Observation) -> Sample {
    Sample {
        time: p.time,
        remaining: 100. - p.used,
    }
}

/// Only a change of window can open a new accounting period. While idle,
/// the provider may keep advancing the deadline until the first use.
pub(crate) fn cycle_change(old: &Observation, p: &Observation) -> Option<BalanceEvent> {
    if old.plan != p.plan
        || old.period != p.period
        || old.id != p.id
        || old.time >= p.time
        || p.reset <= old.reset.saturating_add(1_000)
    {
        return None;
    }
    let start = p.reset.saturating_sub(p.period);
    if !(old.time..=p.time).contains(&start) {
        return None;
    }
    if old.time <= old.reset && old.reset <= p.time && start.abs_diff(old.reset) <= 1_000 {
        Some(BalanceEvent::Scheduled { due: old.reset })
    } else if start.saturating_add(1_000) < old.reset {
        (old.used > 0.).then_some(BalanceEvent::EarlyCycle)
    } else {
        Some(BalanceEvent::NewCycle)
    }
}

fn classify_break(
    old: &Observation,
    p: &Observation,
    gap: bool,
    both_visible: bool,
) -> Option<BreakKind> {
    let same = p.reset.abs_diff(old.reset) <= 1_000;
    let event = if let Some(change) = cycle_change(old, p) {
        change
    } else if p.used < old.used && both_visible {
        if same && !gap && p.used == 0. && p.time < old.reset {
            BalanceEvent::Restored
        } else {
            BalanceEvent::Rise
        }
    } else {
        return (both_visible && same && gap).then_some(BreakKind::Gap);
    };
    Some(BreakKind::Event { event, gap })
}

pub fn runs(rows: &[Value], meter: &Meter, codex_only: bool) -> Vec<Vec<Sample>> {
    series(rows, meter, codex_only).runs
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn idle_deadlines_plan_switches_and_exact_reset_edges() {
        let due = 2 * WEEK;
        let row = |time: u64, reset: u64, used: u64, plan: &str| {
            json!({"provider":"codex","timestampMs":time,"sampleIntervalMs":60_000,
                "data":{"planType":plan,"windows":[{"id":"week","label":"Week",
                "periodMs":WEEK,"resetAt":reset,"usedPercent":used}]}})
        };
        let analyze_pair = |first: Value, last: Value| {
            let meter = crate::meters(&last["data"]).next().unwrap();
            series_in(
                &[first, last],
                &meter,
                true,
                Span {
                    start: WEEK,
                    end: due + 60_000,
                    previous: false,
                },
            )
        };
        for used in [0, 4] {
            let h = analyze_pair(
                row(WEEK, due, 0, "plus"),
                row(WEEK + 60_000, due + 60_000, used, "plus"),
            );
            assert!(h.breaks.is_empty());
        }
        for used in [0, 40] {
            let h = analyze_pair(
                row(WEEK, due, 30, "plus"),
                row(WEEK + 60_000, due, used, "pro"),
            );
            assert_eq!(h.runs.len(), 2);
            assert!(h.breaks.is_empty());
        }
        for used in [0, 30] {
            let h = analyze_pair(
                row(due, due, used, "plus"),
                row(due + 60_000, due + WEEK, 0, "plus"),
            );
            assert_eq!(
                h.breaks[0].kind,
                BreakKind::Event {
                    event: BalanceEvent::Scheduled { due },
                    gap: false
                }
            );
        }
    }

    #[test]
    fn balance_events_distinguish_window_changes_from_rises() {
        let due = 2 * WEEK;
        let at = |now: u64, dt: u64, shift: u64, used: u64| {
            let row = |time, reset, used| {
                json!({"provider":"codex","timestampMs":time,
                "sampleIntervalMs":60_000,"data":{"windows":[{"id":"week","label":"Week",
                "periodMs":WEEK,"resetAt":reset,"usedPercent":used}]}})
            };
            let rows = [row(now - dt, due, 27), row(now, due + shift, used)];
            let meter = crate::meters(&rows[1]["data"]).next().unwrap();
            let history = series(&rows, &meter, true);
            assert!(history.runs.iter().all(|run| run.len() == 1));
            history.breaks.first().map(|edge| edge.kind)
        };
        let classify = |dt, shift, used| at(due - 60_000, dt, shift, used);
        let event = |event, gap| Some(BreakKind::Event { event, gap });
        assert_eq!(
            at(due + 60_000, 180_000, WEEK + 30_000, 28),
            event(BalanceEvent::NewCycle, true)
        );
        assert_eq!(classify(90_000, 0, 0), event(BalanceEvent::Restored, false));
        assert_eq!(classify(60_000, 1000, 26), event(BalanceEvent::Rise, false));
        assert_eq!(classify(90_001, 0, 0), event(BalanceEvent::Rise, true));
        assert_eq!(classify(90_001, 0, 28), Some(BreakKind::Gap));
        assert_eq!(
            classify(60_000, WEEK - 90_000, 5),
            event(BalanceEvent::EarlyCycle, false)
        );
        assert_eq!(classify(60_000, 5_000, 27), None);
        assert_eq!(classify(60_000, 5_000, 0), event(BalanceEvent::Rise, false));
        assert_eq!(classify(0, 0, 0), None);
    }
}
