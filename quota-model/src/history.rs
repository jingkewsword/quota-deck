//! Shared validation and segmentation for balance and consumption charts.
use crate::Meter;
use serde_json::Value;

#[derive(Clone, Copy)]
pub struct Sample {
    pub time: u64,
    pub remaining: f64,
}

#[derive(Clone, Copy)]
pub enum BreakKind {
    Gap,
    Reset,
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
    let mut samples: Vec<_> = input
        .window(id, period)
        .filter(|p| {
            p.time >= span.start && (p.time < span.end || (!span.previous && p.time == span.end))
        })
        .map(|p| (p.time, 100. - p.used, p.reset, p.interval))
        .collect();
    samples.sort_by_key(|sample| sample.0);
    let mut result = History::default();
    let mut previous: Option<(u64, f64, u64)> = None;
    for (time, remaining, reset, interval) in samples {
        let continuous = previous.is_some_and(|(old_time, old_remaining, old_reset)| {
            time > old_time
                && time - old_time <= (interval as f64 * gap_factor.clamp(1., 5.)) as u64
                && reset.abs_diff(old_reset) <= 1_000
                && remaining <= old_remaining
        });
        if !continuous {
            if let Some((old_time, old_remaining, old_reset)) = previous {
                if time > old_time {
                    let gap = time - old_time > (interval as f64 * gap_factor.clamp(1., 5.)) as u64;
                    let kind = if reset.abs_diff(old_reset) <= 1_000
                        && gap
                        && remaining <= old_remaining
                    {
                        Some(BreakKind::Gap)
                    } else if !gap && remaining > old_remaining {
                        Some(BreakKind::Reset)
                    } else {
                        None
                    };
                    if let Some(kind) = kind {
                        result.breaks.push(Break {
                            from: Sample {
                                time: old_time,
                                remaining: old_remaining,
                            },
                            to: Sample { time, remaining },
                            kind,
                        });
                    }
                }
            }
            result.runs.push(Vec::new());
        }
        if let Some(run) = result.runs.last_mut() {
            run.push(Sample { time, remaining });
        }
        previous = Some((time, remaining, reset));
    }
    result
}

pub fn runs(rows: &[Value], meter: &Meter, codex_only: bool) -> Vec<Vec<Sample>> {
    series(rows, meter, codex_only).runs
}
