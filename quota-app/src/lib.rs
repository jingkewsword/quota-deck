//! Host-independent analysis. One dataset per refresh and credential scope.
//! Hosts choose when to run jobs. A settings change never triggers provider I/O.
#[cfg(feature = "providers")]
pub mod refresh;
#[cfg(feature = "providers")]
pub mod collector;
#[cfg(feature = "providers")]
mod follow;
pub mod supplier;

use chrono::{DateTime, Datelike, Local};
use quota_deck_forecast::{
    self as forecast, Mode, RatePlot, WeightedOptions,
    balance::{self, BalanceForecast},
};
use quota_model::{
    Meter,
    calendar::day_segments_with,
    history::{self, History, Span},
    meters,
    observation::{Capabilities, Guidance, LiveQuota, Observations, Source},
    rate::{self, DailyUsage},
};
use serde_json::Value;
use std::sync::{Arc, Mutex};

pub type Rates = Vec<Vec<(u64, f64)>>;

#[derive(Clone, Copy, Default)]
pub struct Options {
    pub mode: Mode,
    pub weighted: WeightedOptions,
    pub smooth_minutes: u16,
    pub previous: bool,
    pub interval_minutes: u64,
}

pub struct Facts {
    pub meter: Meter,
    pub span: Span,
    pub history: History,
    pub daily: Vec<DailyUsage>,
    pub capabilities: Capabilities,
    pub backfill: Option<(f32, f32)>,
    rates: Mutex<Option<((u16, u16), Arc<Rates>)>>,
}

impl Facts {
    fn rates(&self, smooth: u16, radius: u16) -> Arc<Rates> {
        let mut cache = self.rates.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((key, rates)) = cache.as_ref() {
            if *key == (smooth, radius) {
                return rates.clone();
            }
        }
        let rates = Arc::new(rate::measured_rates_tuned(
            &self.history.runs,
            smooth,
            radius,
        ));
        *cache = Some(((smooth, radius), rates.clone()));
        rates
    }
}

pub struct Analysis {
    pub facts: Arc<Facts>,
    pub rates: Arc<Rates>,
    pub green: Option<BalanceForecast>,
    pub gold: Option<RatePlot>,
    pub recommended: Option<(f64, u64)>,
}

type SpanCache = Mutex<Option<(u8, Arc<Vec<Arc<Facts>>>)>>;

pub struct Dataset {
    source: Source,
    provider: LiveQuota,
    meters: Vec<Meter>,
    input: Observations,
    spans: [SpanCache; 2],
}

impl Dataset {
    pub fn codex(snapshot: &Value) -> Self {
        let provider = &snapshot["providers"]["codex"];
        let rows = snapshot["history"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let mut windows = meters(&provider["data"]).collect::<Vec<_>>();
        if !provider["data"]["windows"].is_array() {
            // Stored rows intentionally omit presentation labels.
            if let Some(row) = rows.iter().rev().find(|r| r["provider"] == "codex") {
                let mut data = row["data"].clone();
                if let Some(list) = data["windows"].as_array_mut() {
                    for w in list {
                        w["label"] = "Codex".into();
                    }
                }
                windows = meters(&data).collect();
            }
        }
        Self::new(Source::Codex, provider, windows, rows)
    }

    pub fn custom(provider: &Value, rows: &[Value]) -> Self {
        Self::new(
            Source::Custom,
            provider,
            meters(&provider["data"]).collect(),
            rows,
        )
    }

    fn new(source: Source, provider: &Value, meters: Vec<Meter>, rows: &[Value]) -> Self {
        let input = Observations::parse(rows, source, &meters);
        Self {
            source,
            provider: LiveQuota::parse(provider),
            meters,
            input,
            spans: Default::default(),
        }
    }

    fn facts(&self, previous: bool, gap: f64) -> Arc<Vec<Arc<Facts>>> {
        let key = (gap.clamp(1., 5.) * 10.).round() as u8;
        let mut cache = self.spans[usize::from(previous)]
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some((k, data)) = &*cache {
            if *k == key {
                return data.clone();
            }
        }
        let data = Arc::new({
            self.meters
                .iter()
                .filter_map(|meter| {
                    let caps = self.source.capabilities(meter);
                    if !caps.history || (previous && !caps.previous) {
                        return None;
                    }
                    let span = Span::for_meter(meter, previous)?;
                    let history =
                        history::analyze_with_gap(&self.input, meter, span, f64::from(key) / 10.);
                    let daily = if caps.daily {
                        // The "today" marker changes with the clock and belongs to the host.
                        let days = day_segments_with(span.end, span.duration(), span.start, |t| {
                            let d = DateTime::from_timestamp_millis(t.try_into().ok()?)?
                                .with_timezone(&Local);
                            Some((d.year().try_into().ok()?, d.month() as u16, d.day() as u16))
                        })
                        .unwrap_or_default();
                        rate::daily_usage(&history.runs, span, &days)
                    } else {
                        vec![]
                    };
                    let backfill = if caps.backfill && !previous {
                        balance::backfill(&self.input, meter, &history, span)
                    } else {
                        None
                    };
                    Some(Arc::new(Facts {
                        meter: meter.clone(),
                        span,
                        history,
                        daily,
                        capabilities: caps,
                        backfill,
                        rates: Mutex::default(),
                    }))
                })
                .collect::<Vec<_>>()
        });
        *cache = Some((key, data.clone()));
        data
    }

    pub fn analyze(&self, at: u64, options: Options) -> Vec<Analysis> {
        let facts = self.facts(options.previous, options.weighted.gap_factor);
        let interval = options.interval_minutes.clamp(1, 60);
        let gap = options.weighted.gap_factor.clamp(1., 5.);
        let max_age = (interval as f64 * 60_000. * gap) as u64;
        let live = !options.previous
            && !self.provider.stale
            && !self
                .provider
                .at
                .is_some_and(|t| t > at || at.saturating_sub(t) > max_age);
        let mut guides = if live
            && options.mode != Mode::Off
            && facts
                .iter()
                .any(|f| f.capabilities.guidance == Guidance::Adaptive)
        {
            forecast::calculate_observed(
                &self.input,
                &self.provider,
                options.mode,
                at,
                &Local,
                options.weighted,
            )
            .unwrap_or_default()
        } else {
            vec![]
        };
        facts
            .iter()
            .map(|f| {
                let caps = f.capabilities;
                let green = if live && caps.balance_forecast {
                    balance::forecast_tuned(
                        &self.input,
                        &f.meter,
                        at,
                        interval,
                        options.weighted.forecast_hours,
                        gap,
                    )
                } else {
                    None
                };
                let gold = if caps.guidance == Guidance::Adaptive {
                    guides
                        .iter()
                        .position(|p| {
                            Some(p.id.as_str()) == f.meter.id.as_deref() && p.reset_at == f.span.end
                        })
                        .map(|i| guides.swap_remove(i))
                } else {
                    None
                };
                let recommended = if live && caps.guidance == Guidance::Recommended {
                    f.history
                        .runs
                        .last()
                        .and_then(|r| r.last())
                        .and_then(|p| forecast::recommended(p.remaining, f.span, at))
                } else {
                    None
                };
                Analysis {
                    facts: f.clone(),
                    rates: f.rates(options.smooth_minutes, options.weighted.rate_radius),
                    green,
                    gold,
                    recommended,
                }
            })
            .collect()
    }
}
