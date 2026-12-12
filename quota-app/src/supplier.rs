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
        let id = source["id"].as_str()?;
        self.history.record(source, provider, interval.clamp(1, 60));
        self.datasets.remove(id);
        if source["display"]["balance"] != true && source["display"]["rate"] != true {
            return None;
        }
        let dataset = Arc::new(Dataset::custom(provider, self.history.get(id)?));
        self.datasets.insert(id.to_owned(), dataset.clone());
        Some(dataset)
    }
}
