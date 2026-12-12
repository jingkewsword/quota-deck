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
    let (Some(reset_at), Some(id), Some(period)) =
        (meter.reset_at, meter.id.as_deref(), meter.period_ms)
    else {
        return History::default();
    };
    if codex_only && period > WEEK {
        return History::default();
    }
    let mut samples: Vec<_> = rows
        .iter()
        .filter_map(|row| {
            if codex_only && row["provider"] != "codex" {
                return None;
            }
            let time = row["timestampMs"].as_u64().filter(|t| {
                *t >= span.start
                    && if span.previous {
                        *t < span.end
                    } else {
                        *t <= span.end
                    }
            })?;
            let sample = row["data"]["windows"]
                .as_array()?
                .iter()
                .find(|w| w["id"] == id && w["periodMs"].as_u64() == Some(period))?;
            let reset = match sample["resetAt"].as_u64() {
                Some(reset) => reset,
                None if !codex_only => reset_at,
                None => return None,
            };
            if time < reset.saturating_sub(period.saturating_add(1_000))
                || time > reset.saturating_add(1_000)
            {
                return None;
            }
            let used = sample["usedPercent"]
                .as_f64()
                .filter(|n| (0.0..=100.0).contains(n))?;
            let interval = row["sampleIntervalMs"].as_u64().unwrap_or(300_000);
            Some((time, 100. - used, reset, interval))
        })
        .collect();
    samples.sort_by_key(|sample| sample.0);
    let mut result = History::default();
    let mut previous: Option<(u64, f64, u64)> = None;
    for (time, remaining, reset, interval) in samples {
        let continuous = previous.is_some_and(|(old_time, old_remaining, old_reset)| {
            time > old_time
                && time - old_time <= interval.saturating_add(interval / 2)
                && reset.abs_diff(old_reset) <= 1_000
                && remaining <= old_remaining
        });
        if !continuous {
            if let Some((old_time, old_remaining, old_reset)) = previous {
                if time > old_time {
                    let gap = time - old_time > interval.saturating_add(interval / 2);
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
