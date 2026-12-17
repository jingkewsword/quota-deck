//! Measured custom usage by local date. Keep reset-free observations out of
//! the forecast engine: local midnight is an axis boundary, not a quota reset.
use super::*;
use chrono::{NaiveDate, TimeZone};
use quota_model::{history::Sample, observation::integer};

pub(super) struct Reading {
    id: String,
    sample: Sample,
    interval: u64,
    reset: Option<u64>,
}

pub(super) fn readings(rows: &[Value]) -> Vec<Reading> {
    let mut readings = Vec::new();
    for row in rows {
        let Some(time) = integer(&row["timestampMs"]) else {
            continue;
        };
        let Some(interval) =
            integer(&row["sampleIntervalMs"]).filter(|n| (1..=3_600_000).contains(n))
        else {
            continue;
        };
        for w in row["data"]["windows"].as_array().into_iter().flatten() {
            let Some(id) = w["id"].as_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            let Some(used) = w["usedPercent"]
                .as_f64()
                .filter(|v| (0.0..=100.).contains(v))
            else {
                continue;
            };
            readings.push(Reading {
                id: id.to_owned(),
                sample: Sample {
                    time,
                    remaining: 100. - used,
                },
                interval,
                reset: integer(&w["resetAt"]),
            });
        }
    }
    readings
}

fn day_start(date: NaiveDate) -> Option<u64> {
    // Some time zones skip or repeat a midnight. Pick the first valid local minute.
    (0..1440).find_map(|m| {
        Local
            .from_local_datetime(&date.and_hms_opt(m / 60, m % 60, 0)?)
            .earliest()?
            .timestamp_millis()
            .try_into()
            .ok()
    })
}

impl Dataset {
    pub fn natural_day(&self, at: u64, options: Options) -> Vec<Analysis> {
        if self.source != Source::Custom {
            return vec![];
        }
        let Some(day) = i64::try_from(at)
            .ok()
            .and_then(DateTime::from_timestamp_millis)
            .map(|d| d.with_timezone(&Local).date_naive())
        else {
            return vec![];
        };
        let (Some(start), Some(end)) = (day_start(day), day.succ_opt().and_then(day_start)) else {
            return vec![];
        };
        let span = Span {
            start,
            end,
            previous: false,
        };
        let gap_factor = options.weighted.gap_factor.clamp(1., 5.);
        self.meters
            .iter()
            .filter_map(|meter| {
                let id = meter.id.as_deref()?;
                let mut history = History::default();
                let mut last: Option<&Reading> = None;
                for row in self
                    .readings
                    .iter()
                    .filter(|r| r.id == id && (start..=at).contains(&r.sample.time))
                {
                    if last.is_some_and(|p| row.sample.time <= p.sample.time) {
                        continue;
                    }
                    // Never charge a refill, a change of cycle or a gap as consumption.
                    if last.is_none_or(|p| {
                        row.sample.remaining > p.sample.remaining
                            || row.sample.time - p.sample.time
                                > (row.interval as f64 * gap_factor) as u64
                            || match (p.reset, row.reset) {
                                (Some(a), Some(b)) => {
                                    a.abs_diff(b) > 1000
                                        || (p.sample.time < a && a <= row.sample.time)
                                }
                                (None, None) => false,
                                _ => true,
                            }
                    }) {
                        history.runs.push(vec![]);
                    }
                    history.runs.last_mut()?.push(row.sample);
                    last = Some(row);
                }
                let facts = Arc::new(Facts {
                    meter: meter.clone(),
                    span,
                    history,
                    daily: vec![],
                    backfill: None,
                    capabilities: Capabilities {
                        history: true,
                        daily: false,
                        previous: false,
                        backfill: false,
                        balance_forecast: false,
                        guidance: Guidance::None,
                    },
                    rates: Mutex::default(),
                });
                Some(Analysis {
                    rates: facts.rates(options.smooth_minutes, options.weighted.rate_radius),
                    facts,
                    green: None,
                    gold: None,
                    recommended: None,
                })
            })
            .collect()
    }
}
