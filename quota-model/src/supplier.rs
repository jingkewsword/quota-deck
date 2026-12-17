//! One bounded history per supplier and configuration revision. Hosts own
//! the lifetime of the session, including disconnect and revocation.
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Default)]
pub struct SupplierHistory {
    entries: HashMap<String, (Value, Vec<Value>)>,
}

impl SupplierHistory {
    pub fn get(&self, id: &str) -> Option<&[Value]> {
        self.entries.get(id).map(|(_, rows)| rows.as_slice())
    }

    pub fn remove(&mut self, id: &str) {
        self.entries.remove(id);
    }

    pub fn retain(&mut self, mut active: impl FnMut(&str) -> bool) {
        self.entries.retain(|id, _| active(id));
    }

    pub fn record(&mut self, meta: &Value, provider: &Value, refresh_minutes: u64) {
        let Some(id) = meta["id"].as_str() else {
            return;
        };
        if !provider["data"].is_object() || !provider["error"].is_null() {
            self.remove(id);
            return;
        }
        let (revision, rows) = self.entries.entry(id.to_owned()).or_default();
        let session = json!([meta["revision"], meta["followSession"]]);
        if *revision != session {
            rows.clear();
            *revision = session;
        }
        // Visibility is a view preference, not a change to the authorized session.
        let (Some(t), Some(windows)) = (
            provider["dataAt"].as_u64(),
            provider["data"]["windows"].as_array(),
        ) else {
            return;
        };
        // A local follower may read the same sample more often than it was collected.
        if rows
            .last()
            .and_then(|row| row["timestampMs"].as_u64())
            .is_some_and(|last| t <= last)
        {
            return;
        }
        rows.push(
            json!({"timestampMs": t, "sampleIntervalMs": refresh_minutes.saturating_mul(60_000),
                         "data":{"windows": windows}}),
        );
        if rows.len() > 2016 {
            rows.remove(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Meter;
    #[test]
    fn supplier_rate_only_collects_one_sample_and_plots_measured_rate() {
        let reset = 18_000_000u64;
        let meter = Meter {
            label: "Quota".into(),
            remaining: 80.,
            reset_at: Some(reset),
            id: Some("primary".into()),
            period_ms: Some(reset),
        };
        let mut history = SupplierHistory::default();
        let mut meta = json!({"id":"example","display":{"balance":false,"rate":true}});
        for i in 0..10u64 {
            let provider = json!({"dataAt":3_600_000+i*300_000,"data":{"windows":[{
                "id":"primary","periodMs":reset,"resetAt":reset,"usedPercent":i*2}]}});
            history.record(&meta, &provider, 5);
        }
        assert_eq!(meta["display"]["balance"], false);
        let rows = history.get("example").unwrap();
        assert_eq!(rows.len(), 10);
        assert!(
            !crate::rate::measured_rates(&crate::history::runs(rows, &meter, false)).is_empty()
        );
        meta["display"]["balance"] = json!(true);
        let provider = json!({"dataAt":6_600_000,"data":{"windows":[{"id":"primary"}]}});
        history.record(&meta, &provider, 5);
        history.record(&meta, &provider, 5);
        assert_eq!(history.get("example").unwrap().len(), 11);
        meta["display"] = json!({"balance":false,"rate":false});
        history.record(&meta, &provider, 5);
        assert_eq!(history.get("example").unwrap().len(), 11);
        let provider = json!({"dataAt":6_900_000,"data":{"windows":[{"id":"primary"}]}});
        history.record(&meta, &provider, 5);
        assert_eq!(history.get("example").unwrap().len(), 12);
        meta["display"]["rate"] = json!(true);
        meta["followSession"] = json!("new owner");
        history.record(&meta, &provider, 5);
        assert_eq!(history.get("example").unwrap().len(), 1);
    }

    #[test]
    fn replacing_or_losing_a_source_drops_prior_samples() {
        let mut h = SupplierHistory::default();
        let row = json!({"dataAt":1, "data":{"windows":[]}});
        let mut meta = json!({"id":"a","revision":"r1","display":{"rate":true}});
        h.record(&meta, &row, 5);
        meta["revision"] = json!("r2");
        h.record(&meta, &row, 5);
        assert_eq!(h.get("a").unwrap().len(), 1);
        h.record(&meta, &Value::Null, 5);
        assert!(h.get("a").is_none());
    }
}
