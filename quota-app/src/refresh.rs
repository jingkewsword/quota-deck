//! One authoritative request path per source. The host owns connection policy.
use crate::Dataset;
use quota_deck_core::{extra_service::ExtraService, providers};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub struct Snapshot {
    pub display: Value,
    pub dataset: Arc<Dataset>,
}

pub async fn builtin(
    client: &reqwest::Client,
    profile: Result<&Path, &'static str>,
    minutes: u64,
) -> Snapshot {
    snapshot(providers::refresh(client, profile, minutes.clamp(1, 60)).await)
}

pub const FOLLOW_MS: u64 = 30_000;

pub async fn observe(profile: &Path) -> (Snapshot, Vec<Supplier>) {
    let frame = crate::follow::receive(profile).await;
    let mut result = snapshot(providers::observe(profile));
    let now = providers::clock();
    if let Some(glm) = crate::follow::glm(&frame, now) {
        result.display["providers"]["glm"] = glm;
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
            Supplier { meta, provider }
        })
        .collect();
    (result, suppliers)
}

fn snapshot(mut display: Value) -> Snapshot {
    let dataset = Arc::new(Dataset::codex(&display));
    // Keep scoped observations native. No raw history in display or IPC data.
    if let Some(obj) = display.as_object_mut() {
        obj.remove("history");
    }
    Snapshot { display, dataset }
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
) -> Result<(Snapshot, Vec<Supplier>), &'static str> {
    let path = profile.as_deref().map_err(|e| *e)?;
    let Some(lease) = collector.acquire(path)? else {
        return Ok(observe(path).await);
    };
    let client = providers::client().map_err(|_| "无法创建 HTTPS 客户端")?;
    let (snapshot, suppliers) = tokio::join!(
        builtin(&client, profile.as_deref().map_err(|e| *e), minutes),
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
                    });
                }
                let provider = match custom(&service, &path, id, rev).await {
                    Ok(row) => row["provider"].clone(),
                    Err(error) => serde_json::json!({"data":null,"error":error}),
                };
                Some(Supplier { meta, provider })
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
