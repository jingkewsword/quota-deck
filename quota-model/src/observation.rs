//! One input boundary for measured history and all forecast engines.
//! A batch belongs to one account or one approved custom source revision.
use crate::history::WEEK;
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Codex,
    Glm,
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Guidance {
    None,
    Recommended,
    Adaptive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub history: bool,
    pub daily: bool,
    pub previous: bool,
    pub backfill: bool,
    pub balance_forecast: bool,
    pub guidance: Guidance,
}

impl Source {
    /// Capabilities describe semantics, never user preferences or sample quality.
    pub fn capabilities(self, meter: &crate::Meter) -> Capabilities {
        // Custom JSON mappings accept windows up to 366 days. Codex remains weekly at most.
        let max_period = if self == Self::Custom { 366 * 86_400_000 } else { WEEK };
        let history = self != Self::Glm
            && meter.id.as_deref().is_some_and(|id| !id.is_empty())
            && meter.period_ms.is_some_and(|p| (1..=max_period).contains(&p))
            && crate::history::Span::for_meter(meter, false).is_some();
        let scoped = history && self == Self::Codex;
        Capabilities {
            history,
            daily: scoped,
            previous: scoped,
            backfill: history,
            balance_forecast: scoped
                && meter
                    .period_ms
                    .is_some_and(|p| p == 18_000_000 || p >= 86_400_000),
            guidance: if scoped {
                Guidance::Adaptive
            } else if history {
                Guidance::Recommended
            } else {
                Guidance::None
            },
        }
    }
}

#[derive(Debug)]
pub struct Observation {
    pub id: String,
    pub period: u64,
    pub reset: u64,
    pub time: u64,
    pub used: f64,
    pub interval: u64,
    pub plan: Option<String>,
    pub credits: Option<u64>,
    pub short_capped: bool,
    pub valid_interval: bool,
}

pub fn integer(v: &Value) -> Option<u64> {
    let n = v.as_f64()?;
    (n.fract() == 0. && (0. ..=9_007_199_254_740_991.).contains(&n)).then_some(n as u64)
}

pub fn plan(v: &Value) -> Option<&str> {
    v.as_str().filter(|p| {
        (1..=32).contains(&p.len())
            && p.bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    })
}

#[derive(Default, Debug)]
pub struct Observations {
    codex: bool,
    rows: Vec<(Observation, Option<usize>)>,
    // Most rows repeat the same few dates. Keep a new list only when they change.
    credit_sets: Vec<Vec<CreditExpiry>>,
}

impl Observations {
    pub fn codex(snapshot: &Value) -> Self {
        Self::parse(
            snapshot["history"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default(),
            Source::Codex,
            &[],
        )
    }
    pub fn parse(rows: &[Value], source: Source, meters: &[crate::Meter]) -> Self {
        let mut out = Vec::new();
        let mut credit_sets = Vec::new();
        for row in rows {
            if source == Source::Codex && row["provider"] != "codex" {
                continue;
            }
            if source == Source::Glm {
                continue;
            }
            let Some(time) = integer(&row["timestampMs"]) else {
                continue;
            };
            let data = &row["data"];
            let Some(windows) = data["windows"].as_array() else {
                continue;
            };
            let interval = integer(&row["sampleIntervalMs"]);
            let valid_interval = row["sampleIntervalMs"].is_null()
                || interval.is_some_and(|i| (1..=3_600_000).contains(&i));
            let short_capped = short_capped(data);
            let base = out.len();
            for w in windows {
                let (Some(id), Some(period), Some(used)) = (
                    w["id"].as_str().filter(|s| !s.is_empty()),
                    integer(&w["periodMs"]).filter(|p| *p > 0),
                    w["usedPercent"]
                        .as_f64()
                        .filter(|n| (0. ..=100.).contains(n)),
                ) else {
                    continue;
                };
                let Some(reset) = integer(&w["resetAt"]).or_else(|| {
                    if source != Source::Custom {
                        return None;
                    }
                    meters
                        .iter()
                        .find(|m| m.id.as_deref() == Some(id) && m.period_ms == Some(period))?
                        .reset_at
                }) else {
                    continue;
                };
                if time < reset.saturating_sub(period.saturating_add(1000))
                    || time > reset.saturating_add(1000)
                    || out[base..]
                        .iter()
                        .any(|(o, _): &(Observation, Option<usize>)| o.id == id)
                {
                    continue;
                }
                let credit_set = if source == Source::Codex && period == WEEK {
                    let dates = available_credits(data);
                    if dates.is_empty() {
                        None
                    } else {
                        if credit_sets.last() != Some(&dates) {
                            credit_sets.push(dates);
                        }
                        Some(credit_sets.len() - 1)
                    }
                } else {
                    None
                };
                out.push((
                    Observation {
                        id: id.into(),
                        period,
                        reset,
                        time,
                        used,
                        interval: interval.unwrap_or(300_000),
                        valid_interval,
                        plan: plan(&data["planType"]).map(str::to_owned),
                        credits: integer(&data["credits"]),
                        short_capped,
                    },
                    credit_set,
                ));
            }
        }
        Self {
            codex: source == Source::Codex,
            rows: out,
            credit_sets,
        }
    }
    pub(crate) fn is_codex(&self) -> bool { self.codex }
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &Observation> {
        self.rows.iter().map(|(row, _)| row)
    }

    /// Credits reported on this sample only. Missing metadata never carries forward.
    pub fn with_credits(&self) -> impl DoubleEndedIterator<Item = (&Observation, &[CreditExpiry])> {
        self.rows.iter().map(|(row, index)| {
            (
                row,
                index.map_or(&[][..], |i| self.credit_sets[i].as_slice()),
            )
        })
    }
    pub fn window<'a>(&'a self, id: &'a str, period: u64) -> impl Iterator<Item = &'a Observation> {
        self.iter()
            .filter(move |p| p.id == id && p.period == period)
    }
}

/// Typed live data is deliberately separate from recorded observations.
/// A response with no measured usage may still identify the window.
pub struct LiveWindow {
    pub id: String,
    pub reset: u64,
    pub period: u64,
    pub remaining: Option<f64>,
}

fn short_capped(data: &Value) -> bool {
    data["shortCapped"] == true
        || data["windows"].as_array().is_some_and(|windows| {
            windows.iter().any(|w| {
                integer(&w["periodMs"]) == Some(18_000_000)
                    && w["usedPercent"].as_f64() == Some(100.)
            })
        })
}

fn available_credits(data: &Value) -> Vec<CreditExpiry> {
    data["creditExpiries"]
        .as_array()
        .filter(|_| integer(&data["credits"]).is_some_and(|n| n > 0))
        .into_iter()
        .flatten()
        .filter_map(|v| {
            integer(v).map(CreditExpiry::EpochMs).or_else(|| {
                v.as_str()
                    .filter(|s| s.len() <= 35)
                    .map(|s| CreditExpiry::Rfc3339(s.into()))
            })
        })
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
pub enum CreditExpiry {
    EpochMs(u64),
    Rfc3339(String),
}

pub struct LiveQuota {
    /// Live credits. Sampled dates never replace this list.
    pub credit_expiries: Vec<CreditExpiry>,
    pub credits: Option<u64>,
    pub short_capped: bool,
    pub at: Option<u64>,
    pub stale: bool,
    pub plan: Option<String>,
    pub windows: Vec<LiveWindow>,
}

impl LiveQuota {
    pub fn parse(provider: &Value) -> Self {
        let data = &provider["data"];
        let windows = data["windows"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|w| {
                Some(LiveWindow {
                    id: w["id"].as_str().filter(|s| !s.is_empty())?.into(),
                    reset: integer(&w["resetAt"])?,
                    period: integer(&w["periodMs"]).filter(|p| (1..=WEEK).contains(p))?,
                    remaining: w["usedPercent"]
                        .as_f64()
                        .filter(|n| (0. ..=100.).contains(n))
                        .map(|used| 100. - used),
                })
            })
            .collect();
        Self {
            credit_expiries: available_credits(data),
            credits: integer(&data["credits"]),
            short_capped: short_capped(data),
            at: integer(&provider["dataAt"]),
            stale: provider["stale"] == true || !provider["error"].is_null(),
            plan: plan(&data["planType"]).map(str::to_owned),
            windows,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn credit_metadata_stays_with_its_own_week_and_sample() {
        let row = |credits| {
            json!({"provider":"codex","timestampMs":1000,"data":{"credits":credits,
        "creditExpiries":[null,3000],"windows":[
            {"id":"a","periodMs":WEEK,"usedPercent":10,"resetAt":WEEK},
            {"id":"b","periodMs":18000000,"usedPercent":15,"resetAt":18000000}]}})
        };
        let input = Observations::parse(&[row(1), row(1), row(0)], Source::Codex, &[]);
        assert_eq!(input.iter().count(), 6);
        assert_eq!(input.credit_sets.len(), 1);
        let counts: Vec<_> = input.with_credits().map(|(_, v)| v.len()).collect();
        assert_eq!(counts, [1, 0, 1, 0, 0, 0]);
    }
}
