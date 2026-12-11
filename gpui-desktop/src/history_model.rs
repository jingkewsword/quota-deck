//! Shared validation and segmentation for balance and consumption charts.
use crate::model::Meter;
use serde_json::Value;

#[derive(Clone, Copy)]
pub struct Sample {
    pub time: u64,
    pub remaining: f64,
}

#[derive(Clone, Copy)]
pub enum BreakKind { Gap, Reset }

#[derive(Clone, Copy)]
pub struct Break { pub from: Sample, pub to: Sample, pub kind: BreakKind }

#[derive(Default)]
pub struct History { pub runs: Vec<Vec<Sample>>, pub breaks: Vec<Break> }

pub fn series(rows: &[Value], meter: &Meter, codex_only: bool) -> History {
    let (Some(end), Some(id), Some(period)) = (meter.reset_at, meter.id.as_deref(), meter.period_ms) else {
        return History::default();
    };
    let Some(start) = end.checked_sub(period).filter(|_| period > 0) else { return History::default() };
    if codex_only && period > 7 * 24 * 3_600_000 { return History::default(); }
    let mut samples: Vec<_> = rows.iter().filter_map(|row| {
        if codex_only && row["provider"] != "codex" { return None; }
        let time = row["timestampMs"].as_u64().filter(|t| (start..=end).contains(t))?;
        let sample = row["data"]["windows"].as_array()?.iter().find(|w|
            w["id"] == id && w["periodMs"].as_u64() == Some(period))?;
        let reset = match sample["resetAt"].as_u64() {
            Some(reset) => reset,
            None if !codex_only => end,
            None => return None,
        };
        if time < reset.saturating_sub(period.saturating_add(1_000)) || time > reset.saturating_add(1_000) {
            return None;
        }
        let used = sample["usedPercent"].as_f64().filter(|n| (0.0..=100.0).contains(n))?;
        let interval = row["sampleIntervalMs"].as_u64().unwrap_or(300_000);
        Some((time, 100. - used, reset, interval))
    }).collect();
    samples.sort_by_key(|sample| sample.0);
    let mut result = History::default();
    let mut previous: Option<(u64, f64, u64)> = None;
    for (time, remaining, reset, interval) in samples {
        let continuous = previous.is_some_and(|(old_time, old_remaining, old_reset)| {
            time > old_time && time - old_time <= interval.saturating_add(interval / 2)
                && reset.abs_diff(old_reset) <= 1_000 && remaining <= old_remaining
        });
        if !continuous {
            if let Some((old_time, old_remaining, old_reset)) = previous {
                if time > old_time {
                    let gap = time - old_time > interval.saturating_add(interval / 2);
                    let kind = if reset.abs_diff(old_reset) <= 1_000 && gap && remaining <= old_remaining {
                        Some(BreakKind::Gap)
                    } else if !gap && remaining > old_remaining {
                        Some(BreakKind::Reset)
                    } else { None };
                    if let Some(kind) = kind {
                        result.breaks.push(Break {
                            from: Sample { time: old_time, remaining: old_remaining },
                            to: Sample { time, remaining }, kind,
                        });
                    }
                }
            }
            result.runs.push(Vec::new());
        }
        if let Some(run) = result.runs.last_mut() { run.push(Sample { time, remaining }); }
        previous = Some((time, remaining, reset));
    }
    result
}

pub fn runs(rows: &[Value], meter: &Meter, codex_only: bool) -> Vec<Vec<Sample>> {
    series(rows, meter, codex_only).runs
}
