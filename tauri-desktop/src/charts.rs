//! Adapt Rust results to the existing renderer. History and credentials stay
//! on the native side. No chart action performs a provider request.
use quota_app::{Analysis, Dataset, Options};
use quota_deck_forecast::EarlyDepletion;
use quota_deck_forecast::Mode;
use quota_model::history::{BalanceEvent, BreakKind, CycleMarker};
use serde_json::{json, Value};
use std::sync::Arc;

/// Keep one live forecast decision per account. Jobs compute outside the
/// snapshot lock and only the most recently requested plot can update it.
#[derive(Default)]
pub(crate) struct ChartSession {
    pub dataset: Option<Arc<Dataset>>,
    early: Option<EarlyDepletion>,
    revision: u64,
}

impl ChartSession {
    pub fn replace(&mut self, data: Option<Arc<Dataset>>, same_owner: bool) {
        self.dataset = data;
        self.revision = self.revision.wrapping_add(1);
        if !same_owner {
            self.early = None;
        }
    }

    pub fn request(&mut self) -> Option<(Arc<Dataset>, u64, Option<EarlyDepletion>)> {
        let dataset = self.dataset.clone()?;
        self.revision = self.revision.wrapping_add(1);
        Some((dataset, self.revision, self.early.clone()))
    }

    pub fn finish(&mut self, revision: u64, early: Option<EarlyDepletion>) {
        if self.revision == revision {
            self.early = early;
        }
    }
}

pub fn series(analysis: Vec<Analysis>) -> Vec<Value> {
    analysis
        .into_iter()
        .filter_map(|a| {
            let facts = &a.facts;
            let id = facts.meter.id.as_deref()?;
            let span = facts.span;
            let history = &facts.history;
            let previous = span.previous;
            let week_offset = if facts.meter.period_ms == Some(quota_model::history::WEEK) {
                facts.meter.reset_at.map(|end| end.saturating_sub(span.end) / quota_model::history::WEEK)
            } else {
                None
            };
            let (runs, breaks, markers) = history.codex_balance.as_ref().map_or(
                (history.runs.as_slice(), history.breaks.as_slice(), &[][..]),
                |chart| (chart.runs.as_slice(), chart.breaks.as_slice(), chart.cycles.as_slice()),
            );
            let balance: Vec<Vec<_>> = runs
                .iter()
                .map(|run| run.iter().map(|p| (p.time, p.remaining)).collect())
                .collect();
            let mut gaps = vec![];
            let mut resets = vec![];
            for edge in breaks {
                let (a, b) = (edge.from, edge.to);
                match edge.kind {
                    BreakKind::Gap => gaps.push([(a.time, a.remaining), (b.time, b.remaining)]),
                    BreakKind::Event { event, gap } => {
                        let (kind, due) = match event {
                            BalanceEvent::Scheduled { due } => ("scheduled", Some(due)),
                            BalanceEvent::EarlyCycle => ("earlyCycle", None),
                            BalanceEvent::NewCycle => ("newCycle", None),
                            BalanceEvent::InCycleReset => ("inCycleReset", None),
                            BalanceEvent::Restored => ("restored", None),
                            BalanceEvent::Rise => ("rise", None),
                        };
                        resets.push(json!({"t":b.time, "fromTime":a.time, "from":a.remaining,
                            "to":b.remaining, "kind":kind, "gap":gap, "due":due}))
                    }
                }
            }
            let cycle_markers: Vec<_> = markers.iter().map(|event| {
                if let CycleMarker::Handoff { started_at, ended_at } = *event {
                    return json!({"kind":"cycleHandoff","t":started_at,"endedAt":ended_at,
                        "plotAt":event.time().max(span.start)});
                }
                let kind = match event {
                    CycleMarker::Started { .. } => "cycleStarted",
                    CycleMarker::StartedEarly { .. } => "cycleStartedEarly",
                    CycleMarker::Ended { .. } => "cycleEnded",
                    CycleMarker::Handoff { .. } => unreachable!(),
                };
                let at = event.time();
                if at < span.start {
                    json!({"kind":kind,"t":at,"plotAt":span.start})
                } else {
                    json!({"kind":kind,"t":at})
                }
            }).collect();
            let daily: Vec<_> = facts
                .daily
                .iter()
                .map(|d| {
                    json!({"start": d.start_ms, "end": d.end_ms,
                "used":d.used,"rate":d.rate,"label":d.date})
                })
                .collect();
            let green = a.green;
            let projection = green.map(|line| {
                let start = span.start + (f64::from(line.from.0) * span.duration() as f64).round() as u64;
                let end = quota_deck_forecast::balance::balance_depletion_time(line,span.start,span.end).unwrap_or(span.end);
                json!({"start":start, "end":end, "remaining":f64::from(line.to.1)*100., "depleted":line.depleted})
            });
            let guide: Vec<_> = a
                .gold
                .iter()
                .flat_map(|plot| {
                    plot.guide.iter().map(move |[x, y]| {
                        let t =
                            span.start + (f64::from(*x) * span.duration() as f64).round() as u64;
                        (t, f64::from(*y) * plot.max)
                    })
                })
                .collect();
            Some(json!({
                "id":id, "start":span.start, "end":span.end, "lastWeek":previous, "weekOffset":week_offset,
                "balance":balance, "gaps":gaps, "resets":resets, "cycleMarkers":cycle_markers, "daily":daily,
                "rate":a.rates.as_ref(), "recommended":a.recommended, "backfill":facts.backfill,
                "lookbackMs":green.map(|line|line.lookback_ms),
                "projection":projection, "forecastRate": green.map(|line| line.rate_per_hour),
                "preliminary":green.is_some_and(|line| line.preliminary),
                "budget":a.gold.as_ref().and_then(|p| p.budget),
                "guide":guide,"creditTarget":a.gold.as_ref().and_then(|p|p.credit_target)
            }))
        })
        .collect()
}

// Ship both measured views from the same immutable sampling snapshot. The host
// can change one provider's axis without querying it again or dropping history.
pub fn supplier(dataset: &Dataset, now: u64, options: Options) -> Vec<Value> {
    let mut cycles = series(dataset.analyze(now, options));
    let days = series(dataset.natural_day(now, options));
    days.into_iter()
        .map(|mut day| {
            day["calendar"] = json!(true);
            day["weekOffset"] = Value::Null;
            if let Some(index) = cycles.iter().position(|c| {
                c["id"] == day["id"]
                    && c["start"].as_u64().is_some_and(|t| t <= now)
                    && c["end"].as_u64().is_some_and(|t| now < t)
            }) {
                let mut cycle = cycles.swap_remove(index);
                cycle["naturalDay"] = day;
                cycle
            } else {
                day
            }
        })
        .collect()
}

pub fn codex_with_state(
    snapshot: &Dataset,
    mode: Mode,
    weekly_offset: u8,
    now: u64,
    interval: u64,
    weighted: quota_deck_forecast::WeightedOptions,
    smooth_minutes: u16,
    early: &mut Option<EarlyDepletion>,
) -> Vec<Value> {
    series(snapshot.analyze_with_state(
        now,
        Options {
            mode,
            weighted,
            previous: false,
            weekly_offset: Some(weekly_offset),
            smooth_minutes,
            interval_minutes: interval,
        },
        early,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use quota_model::history::WEEK;

    fn codex(
        snapshot: &Dataset, mode: Mode, offset: u8, now: u64, interval: u64,
        weighted: quota_deck_forecast::WeightedOptions, smooth: u16,
    ) -> Vec<Value> {
        codex_with_state(snapshot, mode, offset, now, interval, weighted, smooth, &mut None)
    }

    #[test]
    fn only_adaptive_keeps_the_early_decision_for_the_same_live_window() {
        const HOUR: u64 = 3_600_000;
        let now = 2 * WEEK;
        let reset = now + 48 * HOUR;
        // A constant 1 pp/h over the last day makes hours to empty equal to
        // the remaining percentage. Vary only that balance for each scenario.
        let make = |left: u64, due: u64, credit: Option<u64>, plan: &str| {
            let data = |ago| json!({
                "planType":plan,"credits":1,"creditExpiries":[credit],
                "windows":[{"id":"secondary_window","label":"Weekly","periodMs":WEEK,
                    "resetAt":due,"usedPercent":100-left-ago}]
            });
            let history: Vec<_> = (0..=24_u64).rev().map(|ago| json!({
                "provider":"codex","timestampMs":now-ago*HOUR,"sampleIntervalMs":HOUR,
                "data":data(ago)
            })).collect();
            Arc::new(Dataset::codex(&json!({
                "providers":{"codex":{"dataAt":now,"data":data(0)}},"history":history
            })))
        };
        let weekly = |left| make(left, reset, None, "plus");
        let mut session = ChartSession::default();
        let draw = |s: &mut ChartSession, input, same, mode, offset| {
            s.replace(Some(input), same);
            let (snapshot, revision, mut early) = s.request().unwrap();
            let plots = codex_with_state(&snapshot, mode, offset, now, 60, Default::default(), 20, &mut early);
            s.finish(revision, early);
            plots.into_iter().next().unwrap()
        };
        let adaptive = |s: &mut ChartSession, left| {
            let plot = draw(s, weekly(left), true, Mode::Adaptive, 0);
            plot["budget"]["depletionAt"].as_u64()
        };
        assert_eq!(adaptive(&mut session, 40), None); // exactly 8 h
        assert_eq!(adaptive(&mut session, 39), Some(now + 39 * HOUR));
        draw(&mut session, weekly(41), true, Mode::Adaptive, 1);
        assert_eq!(adaptive(&mut session, 41), Some(now + 41 * HOUR));
        assert_eq!(adaptive(&mut session, 42), Some(now + 42 * HOUR)); // exactly 6 h
        assert_eq!(adaptive(&mut session, 43), None);
        assert_eq!(adaptive(&mut session, 41), None);

        for (input, same) in [
            (weekly(41), false),
            (make(41, reset, None, "pro"), true),
            (make(42, reset + HOUR, None, "plus"), true),
            (make(40, reset, Some(reset - HOUR), "plus"), true),
        ] {
            assert!(adaptive(&mut session, 39).is_some());
            let plot = draw(&mut session, input, same, Mode::Adaptive, 0);
            assert!(plot["budget"]["depletionAt"].is_null());
        }
        assert!(adaptive(&mut session, 39).is_some());
        let (_, late, old) = session.request().unwrap();
        let advanced = draw(&mut session, weekly(41), true, Mode::Advanced, 0);
        let fresh = codex(&weekly(41), Mode::Advanced, 0, now, 60, Default::default(), 20);
        assert_eq!(advanced, fresh[0]);
        assert!(advanced["budget"].is_null());
        assert_eq!(advanced["guide"].as_array().unwrap().last().unwrap()[0], reset);
        session.finish(late, old);
        assert_eq!(adaptive(&mut session, 41), None);
    }

    #[test]
    fn supplier_days_need_no_reset_and_never_imply_a_budget() {
        use chrono::{Local, TimeZone};
        let now = Local
            .with_ymd_and_hms(2026, 12, 15, 12, 0, 0)
            .unwrap()
            .timestamp_millis() as u64;
        let data = |used| {
            json!({"windows":[
                {"id":"free","label":"No cycle","usedPercent":used},
                {"id":"month","label":"Month","periodMs":30 * 86_400_000u64,"resetAt":now + WEEK,"usedPercent":used}
            ]})
        };
        let rows: Vec<_> = [(86400u64,5),(5400,4),(5100,5),(4800,6),(4500,7),(4200,8),(3900,9),(3600,10),(3300,11),(3000,12),(2700,1),(300,3),(0,4)]
            .into_iter().map(|(ago, used)| json!({"timestampMs":now-ago*1000,"sampleIntervalMs":300000,"data":data(used)})).collect();
        let dataset = Dataset::custom(&json!({"dataAt":now,"data":data(4)}), &rows);
        let out = supplier(&dataset, now, Default::default());
        let day = &out[0];
        assert_eq!(day["calendar"], true);
        assert_eq!(
            day["start"],
            Local
                .with_ymd_and_hms(2026, 12, 15, 0, 0, 0)
                .unwrap()
                .timestamp_millis()
        );
        assert_eq!(
            day["end"],
            Local
                .with_ymd_and_hms(2026, 12, 16, 0, 0, 0)
                .unwrap()
                .timestamp_millis()
        );
        assert_eq!(
            day["balance"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r.as_array().unwrap().len())
                .collect::<Vec<_>>(),
            vec![9, 1, 2]
        );
        assert!(!day["rate"].as_array().unwrap().is_empty());
        assert_eq!(day["resets"], json!([]));
        for key in [
            "backfill",
            "projection",
            "recommended",
            "budget",
            "weekOffset",
        ] {
            assert!(day[key].is_null());
        }
        assert_eq!(out[1]["end"], now + WEEK);
        assert_eq!(out[1]["naturalDay"]["balance"], day["balance"]);
        let tomorrow = supplier(&dataset, now + 86_400_000, Default::default());
        assert_eq!(tomorrow[0]["balance"], json!([]));
    }

    #[test]
    fn confirmed_boundary_uses_the_official_time_without_fabricating_a_balance_sample() {
        let start = 1_800_000_000_000u64;
        let data = |reset, used| {
            json!({"windows":[{"id":"secondary_window","label":"Week",
            "periodMs":WEEK,"resetAt":reset,"usedPercent":used}]})
        };
        let first = start + 60_000;
        let now = first + 300_000;
        let current = data(start + WEEK, 15);
        let snapshot = json!({"providers":{"codex":{"dataAt":now,"data":current}},"history":[
            {"provider":"codex","timestampMs":start-360_000,"sampleIntervalMs":300_000,
             "data":data(start,9)},
            {"provider":"codex","timestampMs":start-60_000,"sampleIntervalMs":300_000,
             "data":data(start,10)},
            {"provider":"codex","timestampMs":first,"sampleIntervalMs":300_000,
             "data":data(start+WEEK-500,3)},
            {"provider":"codex","timestampMs":now,"sampleIntervalMs":300_000,"data":current}
        ]});
        let charts = codex(
            &Dataset::codex(&snapshot),
            Mode::Off,
            0,
            now,
            5,
            Default::default(),
            20,
        );
        assert_eq!(charts[0]["balance"], json!([[[first, 97.0], [now, 85.0]]]));
        assert_eq!(charts[0]["resets"], json!([]));
        assert_eq!(charts[0]["start"], start);
        assert_eq!(charts[0]["cycleMarkers"], json!([
            {"t":start-500,"endedAt":start,"kind":"cycleHandoff","plotAt":start}
        ]));
        assert_eq!(charts[0]["gaps"], json!([]));
    }

    #[test]
    fn early_cycle_reason_survives_clipping_of_the_recovery_pair() {
        let start = 1_800_000_000_000u64;
        let period = 18_000_000;
        let due = start + 10 * 60_000;
        let data = |reset, used| {
            json!({"windows":[{"id":"primary_window","label":"Short",
            "periodMs":period,"resetAt":reset,"usedPercent":used}]})
        };
        let first = start + 60_000;
        let now = first + 300_000;
        let current = data(start + period, 6);
        let snapshot = json!({"providers":{"codex":{"dataAt":now,"data":current}},"history":[
            {"provider":"codex","timestampMs":start-360_000,"sampleIntervalMs":300_000,
             "data":data(due,48)},
            {"provider":"codex","timestampMs":start-240_000,"sampleIntervalMs":300_000,
             "data":data(due,51)},
            {"provider":"codex","timestampMs":first,"sampleIntervalMs":300_000,
             "data":data(start+period,4)},
            {"provider":"codex","timestampMs":now,"sampleIntervalMs":300_000,"data":current}
        ]});
        let charts = codex(
            &Dataset::codex(&snapshot), Mode::Off, 0, now, 5, Default::default(), 20,
        );
        assert_eq!(charts[0]["balance"], json!([[[first, 96.0], [now, 94.0]]]));
        assert_eq!(charts[0]["resets"], json!([]));
        assert_eq!(charts[0]["cycleMarkers"], json!([
            {"t":start,"kind":"cycleStartedEarly"}
        ]));
    }

    #[test]
    fn weeks_page_back_from_reset_without_moving_the_short_window() {
        let reset = 1_800_000_000_000u64;
        let now = reset - 86_400_000;
        let weekly = |end: u64| json!({
            "id":"week","label":"Week","periodMs":WEEK,"resetAt":end,"usedPercent":35
        });
        let current = json!({"windows":[weekly(reset), {
            "id":"short","label":"5h","periodMs":18_000_000,"resetAt":now+60_000,"usedPercent":10
        }]});
        let rows: Vec<_> = (0..=2).map(|n| {
            let end = reset - n * WEEK;
            json!({"provider":"codex", "timestampMs":end-WEEK, "sampleIntervalMs":300_000,
                "data":{"windows":[weekly(end)]}})
        }).collect();
        let input = Dataset::codex(&json!({
            "providers":{"codex":{"dataAt":now,"data":current}}, "history":rows
        }));
        assert_eq!(input.weekly_depth(), 2);
        for n in [0u8, 1, 2, 1, 0] {
            let charts = codex(&input, Mode::Off, n, now, 5, Default::default(), 20);
            let start = reset - (u64::from(n) + 1) * WEEK;
            assert_eq!(charts[0]["start"], start);
            assert_eq!(charts[0]["end"], start + WEEK);
            assert_eq!(charts[0]["weekOffset"], n);
            assert_eq!(charts[0]["lastWeek"], n > 0);
            assert_eq!(charts[0]["balance"], json!([[[start,65.0]]]));
            // One sample per window is enough to draw its point, not enough
            // to display a confirmed cycle start or end.
            assert_eq!(charts[0]["resets"], json!([]));
            assert_eq!(charts[0]["cycleMarkers"], json!([]));
            assert_eq!(charts[1]["end"], now + 60_000);
            assert_eq!(charts[1]["lastWeek"], false);
            assert!(charts[1]["weekOffset"].is_null());
        }
    }

    #[test]
    fn custom_month_has_balance_and_rate() {
        let start = 1_800_000_000_000u64;
        let period = 31 * 86_400_000u64;
        let rows: Vec<_> = (0..=330u64).map(|i| {
            json!({"timestampMs":start+i*1_800_000,"sampleIntervalMs":1_800_000,
                "data":{"windows":[{"id":"primary","label":"Quota","periodMs":period as f64,
                "resetAt":(start+period) as f64,"usedPercent":i as f64/250.0}]}})
        }).collect();
        let now = start + 330 * 1_800_000;
        let provider = json!({"dataAt":now,"data":rows[330]["data"]});
        let dataset = Dataset::custom(&provider, &rows);
        let charts = series(dataset.analyze(now, Options::default()));
        assert_eq!(charts.len(), 1);
        assert_eq!(charts[0]["start"], start);
        assert_eq!(charts[0]["end"], start + period);
        assert!(!charts[0]["balance"].as_array().unwrap().is_empty());
        assert!(!charts[0]["rate"].as_array().unwrap().is_empty());
    }

    #[test]
    fn shared_rates_daily_usage_and_guides_are_independent() {
        let now = 1_800_000_000_000u64;
        let data = |i: u64| {
            json!({"windows":[{"id":"secondary_window","label":"Week",
            "periodMs":WEEK,"resetAt":now+86_400_000,"usedPercent":10.+i as f64/4.}]})
        };
        let history: Vec<_> = (0..=48)
            .map(|i| {
                json!({"provider":"codex",
            "timestampMs":now-(48-i)*300_000,"sampleIntervalMs":300_000,"data":data(i)})
            })
            .collect();
        let snapshot =
            json!({"providers":{"codex":{"dataAt":now,"data":data(48)}},"history":history});
        let dataset = Dataset::codex(&snapshot);
        let current = codex(
            &dataset,
            Mode::Advanced,
            0,
            now,
            5,
            Default::default(),
            20,
        );
        let chart = &current[0];
        assert_eq!(chart["preliminary"], true);
        let projection = &chart["projection"];
        assert!(projection["start"].as_u64().unwrap().abs_diff(now) < 100);
        assert_eq!(projection["depleted"], false);
        assert!((projection["remaining"].as_f64().unwrap() - 6.).abs() < 0.001);
        assert_eq!(chart["lookbackMs"], 14_400_000);
        assert_eq!(chart["rate"][0][0][1], 3.);
        assert!(!chart["daily"].as_array().unwrap().is_empty());
        assert!(
            chart["guide"].as_array().unwrap().len() > 2,
            "four hours of valid use fit the advanced profile"
        );
        let off = codex(&dataset, Mode::Off, 0, now, 5, Default::default(), 20);
        assert_eq!(off[0]["guide"], json!([]));
        assert_eq!(off[0]["rate"], chart["rate"]);
        assert_eq!(off[0]["forecastRate"], chart["forecastRate"]);
        let prior = codex(
            &dataset,
            Mode::Adaptive,
            1,
            now,
            5,
            Default::default(),
            20,
        );
        assert_eq!(prior[0]["lastWeek"], true);
        assert_eq!(prior[0]["balance"], json!([]));
        assert!(prior[0]["forecastRate"].is_null());
        assert_eq!(prior[0]["guide"], json!([]));
        let extra = series(
            Dataset::custom(
                &json!({"data":data(48)}),
                snapshot["history"].as_array().unwrap(),
            )
            .analyze(
                now,
                Options {
                    smooth_minutes: 20,
                    ..Default::default()
                },
            ),
        );
        assert_eq!(extra[0]["rate"], chart["rate"]);
        assert!(extra[0]["forecastRate"].is_null());
        assert!(extra[0]["recommended"][0].is_number());
        assert!(extra[0]["guide"].as_array().unwrap().is_empty());
    }
}
