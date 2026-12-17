//! A session belongs to one profile. Never share samples across configuration revisions.
use crate::Dataset;
use quota_model::supplier::SupplierHistory;
use serde_json::Value;
use std::{collections::HashMap, sync::Arc};

#[derive(Default)]
pub struct Suppliers {
    history: SupplierHistory,
    datasets: HashMap<String, Arc<Dataset>>,
}

impl Suppliers {
    pub fn retain(&mut self, active: impl Fn(&str) -> bool) {
        self.history.retain(&active);
        self.datasets.retain(|id, _| active(id));
    }
    pub fn remove(&mut self, id: &str) {
        self.history.remove(id);
        self.datasets.remove(id);
    }
    pub fn datasets(&self) -> HashMap<String, Arc<Dataset>> {
        self.datasets.clone()
    }

    pub fn record(
        &mut self,
        source: &Value,
        provider: &Value,
        interval: u64,
    ) -> Option<Arc<Dataset>> {
        self.record_with_samples(source, provider, interval, None)
    }

    pub fn record_with_samples(
        &mut self,
        source: &Value,
        provider: &Value,
        interval: u64,
        samples: Option<&mut [Value]>,
    ) -> Option<Arc<Dataset>> {
        let id = source["id"].as_str()?;
        self.history.record(source, provider, interval.clamp(1, 60));
        self.datasets.remove(id);
        let rows = match samples {
            Some(rows) => {
                let fallback = interval.clamp(1, 60) * 60_000;
                for row in rows.iter_mut() {
                    if row["sampleIntervalMs"].is_null() {
                        row["sampleIntervalMs"] = fallback.into();
                    }
                }
                &*rows
            }
            None => self.history.get(id)?,
        };
        let dataset = Arc::new(Dataset::custom(provider, rows));
        self.datasets.insert(id.to_owned(), dataset.clone());
        Some(dataset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Options;
    use serde_json::json;

    #[test]
    fn imported_samples_keep_gaps_in_both_views_even_with_charts_hidden() {
        let mut cache = Suppliers::default();
        let source = json!({"id":"local","revision":"r1","display":{"balance":false,"rate":false}});
        // Local noon avoids date boundaries for the natural-day view.
        let base = chrono::Local::now()
            .date_naive()
            .and_hms_opt(12, 0, 0)
            .unwrap()
            .and_local_timezone(chrono::Local)
            .earliest()
            .unwrap()
            .timestamp_millis() as u64;
        let mut rows: Vec<_> = [0u64, 5, 55, 60]
            .iter()
            .map(|&m| {
                json!({"timestampMs":base + m * 60_000,"sampleIntervalMs":null,
                   "data":{"windows":[{"id":"primary","label":"Quota","usedPercent":m,
                   "periodMs":86_400_000,"resetAt":base + 43_200_000}]}})
            })
            .collect();
        let now = base + 3_600_000;
        let provider = json!({"dataAt":now,"data":rows[3]["data"]});
        let dataset = cache
            .record_with_samples(&source, &provider, 5, Some(&mut rows))
            .unwrap();
        for view in [
            dataset.analyze(now, Options::default()),
            dataset.natural_day(now, Options::default()),
        ] {
            let runs = &view[0].facts.history.runs;
            assert_eq!(runs.iter().map(Vec::len).collect::<Vec<_>>(), [2, 2]);
        }
        assert!(cache.datasets().contains_key("local"));
    }
}
