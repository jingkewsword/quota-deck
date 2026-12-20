//! One authoritative request path per source. The host owns connection policy.
use crate::{
    Dataset,
    collector::{Collector, Turn},
};
use quota_deck_core::{extra_service::ExtraService, providers};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub struct Snapshot {
    pub display: Value,
    pub dataset: Arc<Dataset>,
    pub report_owner: Option<providers::Scope>,
}

pub async fn builtin(
    client: Option<&reqwest::Client>,
    profile: Result<&Path, &'static str>,
    minutes: u64,
) -> Snapshot {
    snapshot(providers::refresh_scoped(client, profile, minutes.clamp(1, 60)).await)
}

pub const FOLLOW_MS: u64 = 30_000;

/// A waiting owner can keep its last display but never relay it or use it
/// as a fresh sample. Recheck Codex independently against the current login.
pub async fn observe(
    collector: &Collector,
    profile: &Path,
    wait_until: Option<u64>,
) -> (Snapshot, Vec<Supplier>) {
    let frame = if wait_until.is_some() {
        collector
            .observed
            .lock()
            .ok()
            .and_then(|previous| {
                previous
                    .as_ref()
                    .filter(|(path, _)| path == profile)
                    .map(|(_, v)| v.clone())
            })
            .unwrap_or_default()
    } else {
        let frame = crate::follow::receive(profile).await;
        if let Ok(mut last) = collector.observed.lock() {
            *last = Some((profile.to_owned(), frame.clone()));
        }
        frame
    };
    let mut result = snapshot(providers::observe_scoped(profile));
    let now = providers::clock();
    if let Some(glm) = crate::follow::glm(&frame, now) {
        result.display["providers"]["glm"] = glm;
    }
    if let Some(at) = wait_until {
        result.display["takeoverAt"] = at.into();
        result.display["historyNotice"] = "已接管采集，等待上次采集的刷新间隔结束".into();
    }
    result.display["followMs"] = FOLLOW_MS.into();
    result.display["sampleMinutes"] = frame["minutes"].as_u64().unwrap_or(5).clamp(1, 60).into();
    let suppliers = quota_deck_core::extra_service::display_sources(profile)
        .unwrap_or_default()
        .into_iter()
        .map(|mut meta| {
            // Do not connect samples across two owners with different credentials.
            meta["followSession"] = frame["session"].clone();
            let provider = crate::follow::extra(&frame, &meta, now)
                .unwrap_or_else(|| providers::sample(Err("等待采集端提供数据")));
            Supplier { meta, provider, samples: None }
        })
        .collect();
    (result, suppliers)
}

fn snapshot((mut display, owner): (Value, Option<providers::Scope>)) -> Snapshot {
    // No scoped rows means there is no report to retain (logout, missing
    // history key, denied authorization, or a fresh profile).
    let report_owner = owner.filter(|_| display["history"].as_array().is_some_and(|r| !r.is_empty()));
    let dataset = Arc::new(Dataset::codex(&display));
    // Keep scoped observations native. No raw history in display or IPC data.
    if let Some(obj) = display.as_object_mut() {
        obj.remove("history");
    }
    Snapshot { display, dataset, report_owner }
}

pub async fn custom(
    service: &ExtraService,
    profile: &Path,
    id: &str,
    revision: &str,
) -> Result<Value, &'static str> {
    service.refresh(profile, id, revision).await
}

pub async fn all(
    collector: Arc<crate::collector::Collector>,
    service: Arc<ExtraService>,
    profile: Result<PathBuf, &'static str>,
    minutes: u64,
    automatic: bool,
) -> Result<(Snapshot, Vec<Supplier>), &'static str> {
    let path = profile.as_deref().map_err(|e| *e)?;
    let lease = match collector.turn(path, automatic)? {
        Turn::Collect(lease) => lease,
        Turn::Follow => return Ok(observe(&collector, path, None).await),
        Turn::WaitUntil(at) => return Ok(observe(&collector, path, Some(at)).await),
    };
    let client = providers::network::glm_for_refresh(path).ok();
    let (snapshot, suppliers) = tokio::join!(
        builtin(client.as_ref(), profile.as_deref().map_err(|e| *e), minutes),
        approved_sources(service, profile.clone().ok())
    );
    lease.publish_builtin(path, &snapshot.display["providers"], minutes);
    for item in &suppliers {
        lease.publish_extra(&item.meta, &item.provider);
    }
    Ok((snapshot, suppliers))
}

pub struct Supplier {
    pub meta: Value,
    pub provider: Value,
    // Validated native history; collector frames carry current readings only.
    pub samples: Option<Vec<Value>>,
}

pub async fn approved_sources(
    service: Arc<ExtraService>,
    profile: Option<PathBuf>,
) -> Vec<Supplier> {
    let Some(profile) = profile else {
        return Vec::new();
    };
    let sources = service.list(&profile).unwrap_or_default();
    let mut result = Vec::new();
    // The core re-checks each approval before sending a request. The frontend
    // never looks up a Key or authorizes an unapproved provider.
    for group in sources.chunks(4) {
        let mut tasks = tokio::task::JoinSet::new();
        for meta in group.iter().cloned() {
            let service = service.clone();
            let path = profile.clone();
            tasks.spawn(async move {
                let (Some(id), Some(rev)) = (meta["id"].as_str(), meta["revision"].as_str()) else {
                    return None;
                };
                if meta["saved"] != true {
                    let message = if meta["needsReview"] == true {
                        "授权需要重新核对，请在设置中处理"
                    } else {
                        "尚未授权，请在设置中配置"
                    };
                    return Some(Supplier {
                        meta,
                        provider: serde_json::json!({"data":null,"error":message}),
                        samples: None,
                    });
                }
                let (provider, samples) = match custom(&service, &path, id, rev).await {
                    Ok(mut row) => {
                        let samples = match row["samples"].take() {
                            Value::Array(rows) => Some(rows),
                            _ => None,
                        };
                        (row["provider"].take(), samples)
                    }
                    Err(error) => (serde_json::json!({"data":null,"error":error}), None),
                };
                Some(Supplier { meta, provider, samples })
            });
        }
        while let Some(item) = tasks.join_next().await {
            if let Ok(Some(item)) = item {
                result.push(item);
            }
        }
    }
    result.sort_by(|a, b| a.meta["id"].as_str().cmp(&b.meta["id"].as_str()));
    result
}
