//! Quota history and measured consumption.
pub mod calendar;
pub mod history;
pub mod rate;

#[derive(Debug, PartialEq)]
pub struct Meter {
    pub label: String,
    pub remaining: f64,
    pub reset_at: Option<u64>,
    pub id: Option<String>,
    pub period_ms: Option<u64>,
}
