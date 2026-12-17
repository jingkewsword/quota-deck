//! Quota history and measured consumption.
pub mod observation;
pub mod calendar;
pub mod history;
pub mod rate;
pub mod report;
pub mod supplier;

#[derive(Clone, Debug, PartialEq)]
pub struct Meter {
    pub label: String,
    pub remaining: f64,
    pub reset_at: Option<u64>,
    pub id: Option<String>,
    pub period_ms: Option<u64>,
}

use serde_json::Value;
pub fn meters(data: &Value) -> impl Iterator<Item = Meter> + '_ {
    data["windows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|w| {
            Some(Meter {
                label: w["label"].as_str()?.into(),
                remaining: 100. - w["usedPercent"].as_f64()?.clamp(0., 100.),
                reset_at: observation::integer(&w["resetAt"]),
                id: w["id"].as_str().map(str::to_owned),
                period_ms: observation::integer(&w["periodMs"]),
            })
        })
}
