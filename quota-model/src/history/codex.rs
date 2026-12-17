//! Retrospective chart boundaries, independent of measured usage and live timers.
use super::{BalanceEvent, Break, BreakKind, Sample, Span, sample};
use crate::observation::{Observation, Observations};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CycleMarker {
    Started { at: u64 },
    StartedEarly { at: u64 },
    Ended { at: u64 },
    Handoff { started_at: u64, ended_at: u64 },
}

impl CycleMarker {
    pub fn time(self) -> u64 {
        match self {
            Self::Started { at } | Self::StartedEarly { at } | Self::Ended { at } => at,
            Self::Handoff { started_at, ended_at } => started_at.max(ended_at),
        }
    }
}

#[derive(Default)]
pub struct CodexBalance {
    pub runs: Vec<Vec<Sample>>,
    pub breaks: Vec<Break>,
    pub cycles: Vec<CycleMarker>,
}

fn same_scope(a: &Observation, b: &Observation) -> bool {
    a.plan == b.plan && a.period == b.period
}

// Reuse the existing #30 deadline-comparison tolerance for corroboration.
// Poll cadence is only used to distinguish gaps in the measured line.
const DEADLINE_TOLERANCE_MS: u64 = 1_000;

#[derive(Default)]
struct Boundaries {
    cycles: Vec<(u64, CycleMarker)>,
    // Incoming sample indices, not synthetic measurements.
    splits: Vec<usize>,
    early_recoveries: Vec<(usize, Option<u64>)>,
}

fn confirm(points: &[&Observation]) -> Boundaries {
    let mut result = Boundaries::default();
    let mut active: Option<&Observation> = None;
    let mut confirmed_at = 0_u64;
    let mut candidate: Option<&Observation> = None;
    let mut has_usage = false;
    let mut scope_start = 0;
    let mut recovery: Option<(&Observation, usize)> = None;
    for (i, &p) in points.iter().enumerate() {
        let previous = i.checked_sub(1).map(|j| points[j]);
        if previous.is_some_and(|old| !same_scope(old, p)) {
            scope_start = i;
            active = None;
            candidate = None;
            recovery = None;
        }
        if let (Some(old), Some(window)) = (previous, active) {
            // A five-minute poll can miss the actual full balance. For a
            // partial recovery, require a transition out of the confirmed
            // deadline, with the inferred new start between these samples.
            let restored = p.used == 0. && p.time < window.reset;
            // The last poll before a gap may carry a corrected deadline.
            // It still belongs to the active window if its interval covers
            // the last confirmed poll. Never chain drift through candidates.
            let prior_covers_confirmation = old.time < window.reset
                && old.reset.saturating_sub(old.period)
                    <= confirmed_at.saturating_add(DEADLINE_TOLERANCE_MS);
            let prior_deadline = old.reset.max(window.reset);
            let changed_window = prior_covers_confirmation
                && p.reset > prior_deadline.saturating_add(DEADLINE_TOLERANCE_MS)
                && p.reset.checked_sub(p.period).is_some_and(|start| {
                    (old.time..=p.time).contains(&start) && start < window.reset
                });
            if same_scope(old, p) && p.used < old.used && (restored || changed_window) {
                recovery = Some((old, i));
            }
        }
        if active.is_some_and(|old| p.reset.abs_diff(old.reset) <= DEADLINE_TOLERANCE_MS) {
            confirmed_at = p.time;
            candidate = None;
            if p.used > 0. {
                recovery = None;
            }
            continue;
        }
        let Some(first) =
            candidate.filter(|old| p.reset.abs_diff(old.reset) <= DEADLINE_TOLERANCE_MS)
        else {
            candidate = Some(p);
            has_usage = p.used > 0.;
            continue;
        };
        has_usage |= p.used > 0.;
        // Two different queries, and evidence that this is an active window,
        // not two idle snapshots that happen to carry the same deadline.
        if p.time <= first.time || !has_usage {
            continue;
        }
        let Some(start) = first.reset.checked_sub(first.period) else {
            continue;
        };
        if start > p.time || (scope_start > 0 && start < points[scope_start - 1].time) {
            continue;
        }
        let mut marker = CycleMarker::Started { at: start };
        if let Some(old) = active {
            if start >= old.reset
                || (old.reset - start <= DEADLINE_TOLERANCE_MS && p.time >= old.reset)
            {
                if start.abs_diff(old.reset) <= DEADLINE_TOLERANCE_MS {
                    marker = CycleMarker::Handoff {
                        started_at: start,
                        ended_at: old.reset,
                    };
                } else {
                    result
                        .cycles
                        .push((p.period, CycleMarker::Ended { at: old.reset }));
                }
            } else if let Some((_, changed_at)) = recovery.filter(|(last_used, changed_at)| {
                let recovered = points[*changed_at];
                last_used.time <= start
                    && recovered.time <= first.time
                    && first.reset > old.reset.saturating_add(DEADLINE_TOLERANCE_MS)
                    && (recovered.used == 0.
                        || (start <= recovered.time
                            && recovered.reset.abs_diff(first.reset) <= DEADLINE_TOLERANCE_MS))
            }) {
                // If full balance was observed before this inferred start,
                // the earlier recovery and new start are distinct events.
                let at = (start <= points[changed_at].time).then_some(start);
                if let Some(at) = at {
                    marker = CycleMarker::StartedEarly { at };
                }
                result.early_recoveries.push((changed_at, at));
            } else {
                // A changed estimate inside an active window is not a new window.
                continue;
            }
        }
        result.cycles.push((p.period, marker));
        let observed_split = points.partition_point(|row| row.time < start);
        if observed_split > 0
            && observed_split <= i
            && same_scope(points[observed_split - 1], points[observed_split])
        {
            result.splits.push(observed_split);
        }
        active = Some(first);
        confirmed_at = p.time;
        candidate = None;
        recovery = None;
    }
    result.splits.sort_unstable();
    result.early_recoveries.sort_unstable_by_key(|&(i, _)| i);
    result
}

pub(super) fn balance(
    input: &Observations,
    id: &str,
    period: u64,
    span: Span,
    gap_factor: f64,
) -> CodexBalance {
    let mut points: Vec<_> = input.iter().filter(|p| p.id == id).collect();
    points.sort_by_key(|p| p.time);
    // A duplicate timestamp is not an independent query.
    points.dedup_by_key(|p| p.time);
    let boundaries = confirm(&points);
    // The live reply anchors the viewport, while confirmation uses the first
    // stable reply. If they describe the same window, allow its true boundary
    // just left of the live chart; the host draws it at the edge.
    let live_start = !span.previous && span.end.checked_sub(period) == Some(span.start);
    let mut normal_ends: Vec<_> = boundaries
        .cycles
        .iter()
        .filter_map(|&(len, marker)| match marker {
            CycleMarker::Ended { at } | CycleMarker::Handoff { ended_at: at, .. }
                if len == period => Some(at),
            _ => None,
        })
        .collect();
    normal_ends.sort_unstable();
    let marker_visible = |time| {
        (span.start..=span.end).contains(&time)
            || (live_start && time < span.start && span.start - time <= DEADLINE_TOLERANCE_MS)
    };
    let mut out = CodexBalance {
        cycles: boundaries
            .cycles
            .into_iter()
            .filter_map(|(event_period, event)| {
                (event_period == period && marker_visible(event.time())).then_some(event)
            })
            .collect(),
        ..Default::default()
    };
    let mut previous: Option<(usize, &Observation)> = None;
    for (i, &p) in points.iter().enumerate() {
        if p.time < span.start {
            continue;
        }
        if p.time > span.end || (span.previous && p.time == span.end) {
            break;
        }
        if p.period != period {
            previous = None;
            continue;
        }
        let mut connect = false;
        if let Some((j, old)) = previous.filter(|(_, old)| same_scope(old, p)) {
            let limit = (p.interval as f64 * gap_factor.clamp(1., 5.)) as u64;
            let gap =
                i != j + 1 || !p.valid_interval || !old.valid_interval || p.time - old.time > limit;
            let crossed = old.time <= old.reset && p.time >= old.reset;
            let split = boundaries.splits.binary_search(&i).is_ok();
            connect = !gap && !crossed && !split && p.used >= old.used;
            let kind = if p.used < old.used {
                let early = boundaries
                    .early_recoveries
                    .binary_search_by_key(&i, |&(row, _)| row)
                    .ok()
                    .map(|j| boundaries.early_recoveries[j].1);
                let event = if early.is_some() {
                    BalanceEvent::InCycleReset
                } else if !gap && !crossed && p.used == 0. {
                    BalanceEvent::Restored
                } else {
                    BalanceEvent::Rise
                };
                // Natural quota replenishment is already shown at the confirmed boundary.
                let ended = normal_ends.partition_point(|due| *due < old.time);
                let normal = normal_ends.get(ended).is_some_and(|due| *due <= p.time);
                if normal || early.flatten().is_some_and(marker_visible) {
                    gap.then_some(BreakKind::Gap)
                } else {
                    Some(BreakKind::Event { event, gap })
                }
            } else {
                gap.then_some(BreakKind::Gap)
            };
            if let Some(kind) = kind {
                out.breaks.push(Break {
                    from: sample(old),
                    to: sample(p),
                    kind,
                });
            }
        }
        if !connect {
            out.runs.push(Vec::new());
        }
        out.runs.last_mut().unwrap().push(sample(p));
        previous = Some((i, p));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::WEEK;
    use serde_json::json;
    const MIN: u64 = 60_000;
    const SHORT: u64 = 300 * MIN;

    fn chart(rows: &[(u64, u64, u64)], period: u64, span_start: u64) -> CodexBalance {
        let values: Vec<_> = rows
            .iter()
            .map(|&(time, reset, used)| {
                json!({
                    "provider":"codex", "timestampMs":time, "sampleIntervalMs":5*MIN,
                    "data":{"planType":"plus","windows":[{"id":"win","label":"Window",
                        "periodMs":period,"resetAt":reset,"usedPercent":used}]}
                })
            })
            .collect();
        let meter = crate::meters(&values.last().unwrap()["data"])
            .next()
            .unwrap();
        super::super::series_in(
            &values,
            &meter,
            true,
            Span {
                start: span_start,
                end: meter.reset_at.unwrap(),
                previous: false,
            },
        )
        .codex_balance
        .unwrap()
    }

    #[test]
    fn weekly_recovery_is_not_a_series_of_new_windows() {
        let zero = WEEK * 2;
        let old = zero + 4 * 24 * 60 * MIN;
        let start = zero + 18 * MIN + 13_000;
        let mut rows = vec![
            (zero - 5 * MIN, old, 48),
            (zero, old, 51),
            (zero + 5 * MIN, zero + 5 * MIN + WEEK, 0),
            (zero + 10 * MIN, zero + 10 * MIN + WEEK, 0),
            (zero + 15 * MIN, zero + 15 * MIN + WEEK, 0),
            (zero + 20 * MIN, start + WEEK, 0),
            (zero + 25 * MIN, start + WEEK, 0),
        ];
        let idle = chart(&rows, WEEK, zero - MIN);
        assert!(idle.cycles.is_empty());
        assert_eq!(idle.breaks.len(), 1);
        assert!(matches!(
            idle.breaks[0].kind,
            BreakKind::Event {
                event: BalanceEvent::Restored,
                ..
            }
        ));
        rows.push((zero + 30 * MIN, start + WEEK, 4));
        let confirmed = chart(&rows, WEEK, zero - MIN);
        assert_eq!(confirmed.cycles, [CycleMarker::Started { at: start }]);
        assert_eq!(confirmed.breaks.len(), 1);
        assert!(matches!(
            confirmed.breaks[0].kind,
            BreakKind::Event {
                event: BalanceEvent::InCycleReset,
                ..
            }
        ));
        assert_eq!(confirmed.runs.len(), 3);
        assert!(confirmed.runs.iter().flatten().all(|p| p.time != start));
    }

    #[test]
    fn stable_early_window_confirms_even_if_polls_miss_full_balance() {
        let due = 2 * SHORT;
        for (start, last_old, first, gap) in [
            (due - 8 * MIN, due - 10 * MIN, due - 5 * MIN, false),
            (due - MIN, due - 17 * MIN, due + 8 * MIN, true),
        ] {
            let next_reset = start + SHORT;
            let rows = [
                (last_old - 5 * MIN, due, 48),
                (last_old, due, 51),
                (first, next_reset, 4),
                (first + 5 * MIN, next_reset, 6),
            ];
            let prior = chart(&rows[..3], SHORT, last_old - MIN);
            assert!(prior.cycles.is_empty());
            let confirmed = chart(&rows, SHORT, last_old - MIN);
            assert_eq!(confirmed.cycles, [CycleMarker::StartedEarly { at: start }]);
            if gap {
                assert_eq!(confirmed.breaks[0].kind, BreakKind::Gap);
            } else {
                assert!(confirmed.breaks.is_empty());
            }
        }
    }

    #[test]
    fn corrected_deadline_before_a_gap_keeps_the_confirmed_cycle() {
        let start = 2 * SHORT;
        let due = start + SHORT;
        let next = start + 12 * MIN;
        let mut rows = [
            (start, due, 10),
            (start + 5 * MIN, due, 15),
            (start + 10 * MIN, due + 2_000, 16),
            (start + 35 * MIN, next + SHORT, 4),
            (start + 40 * MIN, next + SHORT, 7),
        ];
        let early = CycleMarker::StartedEarly { at: next };
        assert!(!chart(&rows[..4], SHORT, start).cycles.contains(&early));
        let confirmed = chart(&rows, SHORT, start);
        assert_eq!(
            confirmed.cycles,
            [CycleMarker::Started { at: start }, early]
        );
        assert_eq!(confirmed.breaks[0].kind, BreakKind::Gap);
        assert_eq!(
            confirmed.runs.iter().map(Vec::len).collect::<Vec<_>>(),
            [3, 2]
        );
        assert_eq!(chart(&rows, SHORT, next).cycles, [early]);

        // A genuinely different intervening window cannot serve as the
        // final observation of the previously confirmed one.
        rows[2].1 = due + 9 * MIN;
        assert!(!chart(&rows, SHORT, start).cycles.contains(&early));
    }

    #[test]
    fn partial_balance_rise_alone_does_not_confirm_early_reset() {
        let due = 2 * SHORT;
        let rows = [
            (due - 20 * MIN, due, 48),
            (due - 15 * MIN, due, 51),
            (due - 10 * MIN, due, 4),
            (due - 5 * MIN, due, 6),
        ];
        let displayed = chart(&rows, SHORT, due - 15 * MIN);
        assert!(displayed.cycles.is_empty());
        assert!(matches!(
            displayed.breaks[0].kind,
            BreakKind::Event {
                event: BalanceEvent::Rise,
                ..
            }
        ));
    }

    #[test]
    fn natural_end_and_backdated_start_survive_a_sampling_gap() {
        let due = 2 * SHORT;
        let start = due + 8 * MIN;
        let rows = [
            (due - 11 * MIN, due, 48),
            (due - 6 * MIN, due, 51),
            (due + 11 * MIN, start + SHORT, 0),
            (due + 16 * MIN, start + SHORT, 4),
        ];
        let pending = chart(&rows[..3], SHORT, due - 12 * MIN);
        assert!(pending.cycles.iter().all(|m| m.time() < due));
        let displayed = chart(&rows, SHORT, due - 12 * MIN);
        assert_eq!(
            displayed.cycles,
            [
                CycleMarker::Ended { at: due },
                CycleMarker::Started { at: start }
            ]
        );
        assert!(matches!(displayed.breaks[0].kind, BreakKind::Gap));
        assert_eq!(displayed.runs.len(), 2);
        let clipped = chart(&rows, SHORT, due + 5 * MIN);
        assert_eq!(clipped.cycles, [CycleMarker::Started { at: start }]);
        assert_eq!(clipped.runs[0][0].time, due + 11 * MIN);
    }

    #[test]
    fn two_seconds_of_deadline_movement_do_not_break_a_full_balance_line() {
        let at = WEEK * 2;
        let rows = [(at, at + WEEK, 0), (at + 5 * MIN, at + WEEK + 2_000, 0)];
        let displayed = chart(&rows, WEEK, at);
        assert_eq!(displayed.runs.len(), 1);
        assert_eq!(displayed.runs[0].len(), 2);
        assert!(displayed.breaks.is_empty() && displayed.cycles.is_empty());
    }

    #[test]
    fn stable_deadline_without_usage_is_not_confirmation() {
        let start = WEEK * 2;
        let rows = [(start, start + WEEK, 0), (start + 5 * MIN, start + WEEK, 0)];
        assert!(chart(&rows, WEEK, start).cycles.is_empty());
    }
}
