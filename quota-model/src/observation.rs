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
        let history = self != Self::Glm
            && meter.id.as_deref().is_some_and(|id| !id.is_empty())
            && meter.period_ms.is_some_and(|p| (1..=WEEK).contains(&p))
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
pub struct Observations(Vec<Observation>);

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
            let short_capped = data["shortCapped"] == true
                || windows.iter().any(|w| {
                    integer(&w["periodMs"]) == Some(18_000_000)
                        && w["usedPercent"].as_f64() == Some(100.)
                });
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
                    || out[base..].iter().any(|o: &Observation| o.id == id)
                {
                    continue;
                }
                out.push(Observation {
                    id: id.into(),
                    period,
                    reset,
                    time,
                    used,
                    interval: interval.unwrap_or(300_000),
                    valid_interval,
                    plan: plan(&data["planType"]).map(str::to_owned),
                    short_capped,
                });
            }
        }
        Self(out)
    }
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &Observation> {
        self.0.iter()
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

pub enum CreditExpiry {
    EpochMs(u64),
    Rfc3339(String),
}

pub struct LiveQuota {
    /// Available credits only, kept separate from sampled usage.
    pub credit_expiries: Vec<CreditExpiry>,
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
            credit_expiries: data["creditExpiries"]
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
                .collect(),
            at: integer(&provider["dataAt"]),
            stale: provider["stale"] == true || !provider["error"].is_null(),
            plan: plan(&data["planType"]).map(str::to_owned),
            windows,
        }
    }
}
