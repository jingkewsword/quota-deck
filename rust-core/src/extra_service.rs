//! Saved supplier consent binds one Key to an exact config revision and address set.
//! No provider can use another provider's entry, an implicit proxy, a redirect, or an
//! unreviewed DNS answer. The API exposes reviews and normalized data only.
use crate::{
    credentials,
    custom_source::{self, Source},
    providers::{
        self,
        network::{ExtraRoute, Route},
    },
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::Path,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::sync::Mutex as AsyncMutex;
use zeroize::Zeroizing;

mod draft;
mod tunnel;
pub use draft::{AuthHeader, SlotDraft, SupplierDraft};

const CONFIG_LIMIT: usize = custom_source::MAX_SOURCES * custom_source::SOURCE_BYTES;
const VAULT: &str = "io.github.moyf.quota-deck-rust/extra/";
const REAUTHORIZE: &str = "地址或配置已变化，已暂停；请核对并重新授权";
const MISSING: &str = "未授权此供应商";

fn target(id: &str) -> Result<String, &'static str> {
    if id.len() > 40
        || !id.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        || !id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || matches!(id, "codex" | "glm" | "constructor")
    {
        return Err("供应商 ID 无效");
    }
    Ok(format!("{VAULT}{id}"))
}

fn config(profile: &Path) -> Result<Value, &'static str> {
    let bytes = providers::read_bounded(&profile.join("extra-providers.json"), CONFIG_LIMIT)
        .map_err(|_| "未找到可读的自定义供应商配置")?;
    serde_json::from_slice(&bytes).map_err(|_| "自定义供应商配置不是有效 JSON")
}
/// Only read the visible display configuration. Followers have no need for
/// provider credentials, network bindings or the leader's settings.
pub fn display_sources(profile: &Path) -> Result<Vec<Value>, &'static str> {
    let config = config(profile)?;
    Ok(custom_source::visible(&config)?
        .into_iter()
        .map(|s| s.meta())
        .collect())
}

fn source<'a>(config: &'a Value, id: &str) -> Result<Source<'a>, &'static str> {
    custom_source::visible(config)?
        .into_iter()
        .find(|s| s.id == id)
        .ok_or("找不到当前启用的供应商")
}
fn current(profile: &Path, id: &str, expected: &str) -> bool {
    config(profile)
        .ok()
        .is_some_and(|v| source(&v, id).is_ok_and(|s| s.revision == expected))
}

fn same_request(profile: &Path, id: &str, expected: &[u8; 32]) -> bool {
    config(profile)
        .ok()
        .is_some_and(|v| source(&v, id).is_ok_and(|s| &s.request_identity() == expected))
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn fingerprint(ips: &[Ipv4Addr]) -> [u8; 32] {
    let mut sum = Sha256::new();
    sum.update(b"qd-extra-network-v1\0");
    for ip in ips {
        sum.update(ip.octets());
    }
    sum.finalize().into()
}
fn private(ip: Ipv4Addr) -> bool {
    ip.is_private()
}
fn checked_ips(
    ips: impl Iterator<Item = Ipv4Addr>,
    allow_private: bool,
) -> Result<Vec<Ipv4Addr>, &'static str> {
    let mut out: Vec<_> = ips.take(65).collect();
    if out.is_empty()
        || out.len() > 64
        || out
            .iter()
            .any(|&ip| !custom_source::public_ipv4(ip) && !(allow_private && private(ip)))
    {
        return Err("供应商地址包含不支持或未允许的 IPv4");
    }
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

struct Endpoint {
    url: reqwest::Url,
    addresses: Vec<Ipv4Addr>,
    fingerprint: [u8; 32],
}
async fn endpoint(s: &Source<'_>) -> Result<Endpoint, &'static str> {
    let mut url = reqwest::Url::parse(s.url).map_err(|_| "供应商地址无效")?;
    if s.loopback {
        // The literal host and explicit port were checked before parsing.
        // Pin localhost to IPv4 without using DNS, proxies or the hosts file.
        url.set_host(Some("127.0.0.1"))
            .map_err(|_| "本机地址无效")?;
        let addresses = vec![Ipv4Addr::LOCALHOST];
        return Ok(Endpoint {
            url,
            fingerprint: fingerprint(&addresses),
            addresses,
        });
    }
    let host = url
        .host_str()
        .filter(|h| h.contains('.') && h.parse::<IpAddr>().is_err())
        .ok_or("供应商只支持 HTTPS 域名")?;
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("供应商地址无效");
    }
    let dns = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::net::lookup_host((host, 443)),
    )
    .await
    .map_err(|_| "供应商 DNS 超时")?
    .map_err(|_| "供应商 DNS 查询失败")?;
    let addresses = checked_ips(
        dns.filter_map(|a| match a.ip() {
            IpAddr::V4(i) => Some(i),
            _ => None,
        }),
        s.allow_private,
    )?;
    let fingerprint = fingerprint(&addresses);
    Ok(Endpoint {
        url,
        addresses,
        fingerprint,
    })
}
fn credential<'a>(record: &'a [u8], rev: &[u8; 32], dns: Option<&[u8; 32]>) -> Option<&'a str> {
    if record.get(..32)? != rev || dns.is_some_and(|d| record.get(32..64) != Some(d)) {
        return None;
    }
    let key = std::str::from_utf8(record.get(64..)?).ok()?;
    credentials::valid(key).then_some(key)
}

#[derive(Default)]
pub struct ExtraService {
    locks: Mutex<HashMap<String, Weak<AsyncMutex<()>>>>,
}
impl ExtraService {
    fn lock(&self, id: &str) -> Result<Arc<AsyncMutex<()>>, &'static str> {
        let mut locks = self.locks.lock().map_err(|_| "供应商服务不可用")?;
        locks.retain(|_, v| v.strong_count() > 0);
        if let Some(existing) = locks.get(id).and_then(Weak::upgrade) {
            return Ok(existing);
        }
        let lock = Arc::new(AsyncMutex::new(()));
        locks.insert(id.to_owned(), Arc::downgrade(&lock));
        Ok(lock)
    }
    pub fn list(&self, profile: &Path) -> Result<Vec<Value>, &'static str> {
        let value = config(profile)?;
        custom_source::visible(&value)?
            .into_iter()
            .map(|s| {
                let name = target(s.id)?;
                let revision = s.request_identity();
                let mut meta = s.meta();
                match credentials::get_blob(&name) {
                    Ok(Some(row)) => {
                        meta["saved"] = json!(credential(&row, &revision, None).is_some());
                        meta["needsReview"] = json!(meta["saved"] == false);
                    }
                    Ok(None) => {
                        meta["saved"] = json!(false);
                    }
                    Err(_) => {
                        meta["saved"] = json!(false);
                        meta["needsReview"] = json!(true);
                    }
                }
                Ok(meta)
            })
            .collect()
    }
    pub fn website(
        &self,
        profile: &Path,
        id: &str,
        revision: &str,
    ) -> Result<String, &'static str> {
        let value = config(profile)?;
        let s = source(&value, id)?;
        if s.revision != revision {
            return Err(REAUTHORIZE);
        }
        let url = reqwest::Url::parse(s.website().ok_or("此供应商未设置网站")?)
            .map_err(|_| "网站地址无效")?;
        if url.scheme() != "https"
            || url.host_str().is_none_or(|h| h.parse::<IpAddr>().is_ok())
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err("网站地址无效");
        }
        Ok(url.to_string())
    }
    /// Resolve and display the entire set to the user before saving the Key.
    /// This command does not contact the quota endpoint and reads no Key.
    pub async fn inspect(&self, profile: &Path, id: &str) -> Result<Value, &'static str> {
        let value = config(profile)?;
        let s = source(&value, id)?;
        let end = endpoint(&s).await?;
        if !current(profile, id, &s.revision) {
            return Err(REAUTHORIZE);
        }
        Ok(
            json!({"source":s.meta(),"addresses":end.addresses,"binding":hex(&end.fingerprint),
            "private":end.addresses.iter().copied().any(private),"header":s.header}),
        )
    }
    /// Save consents only for the exact revision/address set the user saw.
    pub async fn authorize(
        &self,
        profile: &Path,
        id: &str,
        revision: &str,
        binding: &str,
        key: String,
    ) -> Result<(), &'static str> {
        let key = Zeroizing::new(key);
        let trimmed = key.trim();
        if !credentials::valid(trimmed) {
            return Err("API Key 为空或格式无效");
        }
        let name = target(id)?;
        let l = self.lock(id)?;
        let _guard = l.lock().await;
        let value = config(profile)?;
        let s = source(&value, id)?;
        let rev = s.request_identity();
        if s.revision != revision {
            return Err(REAUTHORIZE);
        }
        let end = endpoint(&s).await?;
        if hex(&end.fingerprint) != binding || !current(profile, id, revision) {
            return Err(REAUTHORIZE);
        }
        let mut row = Zeroizing::new(Vec::with_capacity(64 + trimmed.len()));
        row.extend_from_slice(&rev);
        row.extend_from_slice(&end.fingerprint);
        row.extend_from_slice(trimmed.as_bytes());
        credentials::set_blob(&name, &row).map_err(|_| "无法将 Key 保存到系统凭据存储")
    }
    pub async fn revoke(&self, id: &str) -> Result<(), &'static str> {
        let name = target(id)?;
        let l = self.lock(id)?;
        let _guard = l.lock().await;
        credentials::clear(&name).map_err(|_| "无法清除已保存的供应商凭据")
    }
    fn network_route(profile: &Path, id: &str, revision: &str) -> Result<ExtraRoute, &'static str> {
        target(id)?;
        let value = config(profile)?;
        let s = source(&value, id)?;
        if s.revision != revision {
            return Err(REAUTHORIZE);
        }
        if s.loopback {
            return Err("本机接口只支持直连");
        }
        Ok(ExtraRoute::new(&s.request_identity()))
    }

    pub fn network_settings(
        &self,
        profile: &Path,
        id: &str,
        revision: &str,
    ) -> Result<Value, &'static str> {
        Self::network_route(profile, id, revision)?.settings(profile)
    }

    pub async fn save_network(
        &self,
        profile: &Path,
        id: &str,
        revision: &str,
        draft: &Value,
    ) -> Result<Value, &'static str> {
        let lock = self.lock(id)?;
        let _guard = lock.lock().await;
        Self::network_route(profile, id, revision)?.save(profile, draft)
    }

    pub async fn test_network(
        &self,
        profile: &Path,
        id: &str,
        revision: &str,
        draft: &Value,
    ) -> Result<(), &'static str> {
        // Only return success or a static error. Never cache, adopt a new DNS
        // set, revoke a credential, or save a route during a network probe.
        self.query(profile, id, revision, Some(draft), false)
            .await
            .map(|_| ())
    }

    pub async fn refresh(
        &self,
        profile: &Path,
        id: &str,
        revision: &str,
    ) -> Result<Value, &'static str> {
        self.query(profile, id, revision, None, false).await
    }

    pub async fn refresh_manual(
        &self,
        profile: &Path,
        id: &str,
        revision: &str,
    ) -> Result<Value, &'static str> {
        self.query(profile, id, revision, None, true).await
    }

    async fn query(
        &self,
        profile: &Path,
        id: &str,
        revision: &str,
        draft: Option<&Value>,
        manual: bool,
    ) -> Result<Value, &'static str> {
        let name = target(id)?;
        let l = self.lock(id)?;
        let _guard = l.lock().await;
        let value = config(profile)?;
        let s = source(&value, id)?;
        if s.revision != revision {
            return Err(REAUTHORIZE);
        }
        let rev = s.request_identity();
        let route = if s.loopback {
            if draft.is_some() {
                return Err("本机接口只支持直连");
            }
            Route::Direct
        } else {
            ExtraRoute::new(&rev).resolve(profile, draft)?
        };
        let revoke_if_collecting = |err| {
            if draft.is_none() {
                credentials::clear(&name).map_err(|_| err)?;
            }
            Ok::<(), &'static str>(())
        };
        let row = credentials::get_blob(&name)
            .map_err(|_| "供应商凭据不可用，请重新授权")?
            .ok_or(MISSING)?;
        if credential(&row, &rev, None).is_none() {
            revoke_if_collecting("配置已变更且无法清除旧授权")?;
            return Err(REAUTHORIZE);
        }
        // Resolve every time; comparison and TLS pinning both use this snapshot.
        let end = endpoint(&s).await?;
        let Some(key) = credential(&row, &rev, Some(&end.fingerprint)) else {
            revoke_if_collecting("网络已变更且无法清除旧授权")?;
            return Err(REAUTHORIZE);
        };
        if !current(profile, id, revision) {
            if !same_request(profile, id, &rev) {
                revoke_if_collecting("配置已变更且无法清除旧授权")?;
            }
            return Err("配置已更新，本次结果不再使用");
        }
        let header = Zeroizing::new(format!("{}{key}", s.prefix));
        let mut header =
            reqwest::header::HeaderValue::from_str(&header).map_err(|_| "Key 格式无效")?;
        header.set_sensitive(true);
        let response = match route {
            Route::Manual(proxy) => tunnel::get(&proxy, &end, s.header, header).await,
            Route::Auto => return Err("自定义供应商不支持自动代理"),
            Route::Direct => {
                let host = end.url.host_str().ok_or("供应商地址无效")?;
                let mut client = reqwest::Client::builder()
                    .timeout(Duration::from_secs(if s.loopback { 38 } else { 12 }))
                    .https_only(!s.loopback)
                    .no_proxy()
                    .no_gzip()
                    .no_brotli()
                    .no_deflate()
                    .no_zstd()
                    .redirect(reqwest::redirect::Policy::none());
                if !s.loopback {
                    client = client.resolve(host, SocketAddr::from((end.addresses[0], 443)));
                }
                let mut request = client
                    .build()
                    .map_err(|_| "供应商连接不可用")?
                    .get(end.url.clone());
                if s.loopback && manual {
                    request = request.header("Cache-Control", "no-cache");
                }
                providers::fetch_with_encoding_policy(
                    request
                        .header(s.header, header)
                        .header("Accept", "application/json")
                        .header("Accept-Encoding", "identity"),
                    true,
                )
                .await
            }
        };
        if !current(profile, id, revision) {
            if !same_request(profile, id, &rev) {
                revoke_if_collecting("配置已变更且无法清除旧授权")?;
            }
            return Err("配置已更新，本次结果不再使用");
        }
        let response = response?;
        let now = providers::clock();
        let (sampled_at, stale) = if s.loopback {
            local_sample_time(&response, now)?
        } else {
            (now, false)
        };
        // Relative resets belong to the measurement, not the time we read the cache.
        let mut data = s.map(&response, sampled_at)?;
        // Only these labels originate in the untrusted response; never echo an
        // accidentally reflected credential in them. Leave fixed window IDs alone.
        let redact = |r: &mut Value| {
            if r.as_str()
                .is_some_and(|x| x == key || (key.len() >= 8 && x.contains(key)))
            {
                *r = json!("（已隐藏）");
            }
        };
        if let Some(plan) = data.get_mut("planType") {
            redact(plan);
        }
        if let Some(rows) = data.get_mut("details").and_then(Value::as_array_mut) {
            for row in rows {
                if let Some(v) = row.get_mut("type") {
                    redact(v);
                }
                if let Some(v) = row.get_mut("label") {
                    redact(v);
                }
            }
        }
        let mut provider = providers::sample(Ok(data));
        if s.loopback {
            provider["dataAt"] = json!(sampled_at);
            if stale {
                provider["stale"] = json!(true);
                provider["error"] = json!("本机采集未更新");
            }
        }
        let mut result = json!({"source":s.meta(),"provider":provider});
        if s.loopback {
            if let Some(rows) = local_history(&response, &result["provider"]) {
                result["samples"] = Value::Array(rows);
            }
        }
        Ok(result)
    }
}

fn local_sample_time(response: &Value, now: u64) -> Result<(u64, bool), &'static str> {
    let stale = match response.get("stale") {
        Some(v) => v.as_bool().ok_or("本机接口缓存状态无效")?,
        None => false,
    };
    let at = match response.get("sampledAtMs") {
        Some(v) => v
            .as_u64()
            .filter(|t| *t > 0 && *t <= now)
            .ok_or("本机接口采集时间无效")?,
        None if stale => return Err("本机旧数据缺少采集时间"),
        None => now,
    };
    Ok((at, stale))
}

// A local history can be a regular rollup, independent of the desktop poll.
// Require repeated evidence for one grid. An isolated gap cannot set the
// schedule, and the partial interval to the live reading is never a vote.
fn history_step(points: &[Value]) -> Option<u64> {
    let gaps = points.windows(2).map(|pair| {
        pair[1]["timestampMs"].as_u64()?.checked_sub(pair[0]["timestampMs"].as_u64()?)
    });
    let step = gaps.clone().min()??;
    if !(60_000..=3_600_000).contains(&step) {
        return None;
    }
    let mut regular = 0;
    for gap in gaps {
        let gap = gap?;
        if gap % step != 0 {
            return None;
        }
        regular += usize::from(gap == step);
    }
    (regular >= 4 && regular * 2 > points.len() - 1).then_some(step)
}

// Only numeric, in-cycle observations can enter the native chart cache.
// Fall back to polling history if the optional series is malformed.
fn local_history(response: &Value, provider: &Value) -> Option<Vec<Value>> {
    let points = response.get("usageHistory")?.as_array()?;
    let [window] = provider["data"]["windows"].as_array()?.as_slice() else {
        return None;
    };
    let now = provider["dataAt"].as_u64()?;
    let end = window["resetAt"].as_f64()? as u64;
    let start = end.checked_sub(window["periodMs"].as_f64()? as u64)?;
    if window["id"] != "primary" || !(start..end).contains(&now)
        || points.is_empty() || points.len() > 2015 {
        return None;
    }
    let mut rows = Vec::with_capacity(points.len() + 1);
    let mut earliest = start;
    let interval = match response.get("sampleIntervalMs") {
        Some(v) => Some(v.as_u64().filter(|i| (1..=3_600_000).contains(i))?),
        None => None,
    };
    for pair in points {
        let [time, used] = pair.as_array()?.as_slice() else { return None };
        let time = time.as_u64().filter(|t| (earliest..now).contains(t))?;
        let used = used.as_f64().filter(|v| (0.0..=100.0).contains(v))?;
        earliest = time + 1;
        let mut meter = window.clone();
        meter["usedPercent"] = json!(used);
        rows.push(json!({"timestampMs":time,"sampleIntervalMs":interval,
            "data":{"windows":[meter]}}));
    }
    let interval = interval.or_else(|| {
        let step = history_step(&rows)?;
        for row in &mut rows {
            row["sampleIntervalMs"] = json!(step);
        }
        Some(step)
    });
    rows.push(json!({"timestampMs":now,"sampleIntervalMs":interval,
        "data":{"windows":[window]}}));
    Some(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cached_local_time_anchors_relative_resets_and_requires_stale_timestamp() {
        let cfg = json!({"id":"test","name":"Test","auth":{"env":"TEST_KEY","header":"X-API-Key"},
            "request":{"allowLocal":true,"url":"http://localhost:18765/test"},
            "slots":[{"id":"primary","label":"Sample","used":{"path":["used"],"unit":"percent"},
            "reset":{"path":["reset"],"unit":"in-seconds"}}]});
        let source = custom_source::parse(&cfg).unwrap();
        let snapshot = json!({"sampledAtMs":3_600_000,"stale":true,"used":20,"reset":3600});
        for now in [3_600_000, 4_800_000] {
            let (at, stale) = local_sample_time(&snapshot, now).unwrap();
            assert!(stale);
            assert_eq!(source.map(&snapshot, at).unwrap()["windows"][0]["resetAt"], 7_200_000.0);
        }
        assert_eq!(local_sample_time(&json!({}), 100), Ok((100, false)));
        for bad in [json!({"stale":true}), json!({"stale":1}), json!({"sampledAtMs":0}),
                    json!({"sampledAtMs":101})] {
            assert!(local_sample_time(&bad, 100).is_err());
        }
    }

    #[test]
    fn imported_rollup_keeps_real_gaps_and_ignores_the_partial_live_interval() {
        let step = 1_800_000u64;
        let at = 8 * step + 60_000;
        let provider = json!({"dataAt":at,"data":{"windows":[{"id":"primary",
            "periodMs":10 * step,"resetAt":10 * step,"usedPercent":9}]}});
        let mut response = json!({"usageHistory":[[0,0],[step,1],[2*step,2],[3*step,3],
            [6*step,6],[7*step,7],[8*step,8]]});
        let rows = local_history(&response, &provider).unwrap();
        assert!(rows.iter().all(|r| r["sampleIntervalMs"] == step));
        assert_eq!(rows.len(), 8);
        assert_eq!(rows[4]["timestampMs"], 6 * step);
        response["sampleIntervalMs"] = json!(300_000);
        let rows = local_history(&response, &provider).unwrap();
        assert!(rows.iter().all(|r| r["sampleIntervalMs"] == 300_000));
        assert_eq!(history_step(&rows[..2]), None);
        response.as_object_mut().unwrap().remove("sampleIntervalMs");
        response["usageHistory"][3][0] = json!(3 * step + 1);
        let rows = local_history(&response, &provider).unwrap();
        assert!(rows.iter().all(|r| r["sampleIntervalMs"].is_null()));
    }

    #[test]
    fn local_samples_are_bounded_and_end_with_the_live_measurement() {
        let provider = json!({"dataAt":300,"data":{"windows":[{"id":"primary",
            "periodMs":300.0,"resetAt":400.0,"usedPercent":3}]}});
        let rows = local_history(&json!({"usageHistory":[[100,0],[200,2]]}), &provider).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[2]["timestampMs"], 300);
        assert_eq!(rows[2]["data"]["windows"][0]["usedPercent"], 3);
        assert!(rows.iter().all(|row| row["sampleIntervalMs"].is_null()));
        let mut response = json!({"usageHistory":[[100,0],[200,2]],"sampleIntervalMs":50});
        let samples = local_history(&response, &provider).unwrap();
        assert!(samples.iter().all(|row| row["sampleIntervalMs"] == 50));
        response["sampleIntervalMs"] = json!(0);
        assert!(local_history(&response, &provider).is_none());
        for bad in [json!([[99,0]]), json!([[300,0]]), json!([[100,0],[100,1]]),
                    json!([[100,101]]), json!([[150,"private"]])] {
            assert!(local_history(&json!({"usageHistory":bad}), &provider).is_none());
        }
    }

    #[tokio::test]
    async fn loopback_is_pinned_without_dns() {
        let cfg = json!({"id":"test","name":"Test","auth":{"env":"TEST_KEY","header":"X-API-Key"},
            "request":{"allowLocal":true,"url":"http://localhost:18765/test"},
            "slots":[{"id":"primary","label":"Sample","used":{"path":["used"],"unit":"percent"}}]});
        let s = custom_source::parse(&cfg).unwrap();
        let e = endpoint(&s).await.unwrap();
        assert_eq!(e.addresses, [Ipv4Addr::LOCALHOST]);
        assert_eq!(e.url.as_str(), "http://127.0.0.1:18765/test");
        assert!(checked_ips([Ipv4Addr::LOCALHOST].into_iter(), true).is_err());
    }

    #[test]
    fn consent_requires_same_revision_and_normalized_dns_set() {
        let a = Ipv4Addr::new(8, 8, 8, 8);
        let b = Ipv4Addr::new(9, 9, 9, 9);
        let list = checked_ips([a, b, a].into_iter(), false).unwrap();
        let swapped = checked_ips([b, a].into_iter(), false).unwrap();
        assert_eq!(list, swapped);
        let hash = fingerprint(&list);
        assert_ne!(hash, fingerprint(&[a]));
        let mut row = Vec::new();
        row.extend_from_slice(&[1; 32]);
        row.extend_from_slice(&hash);
        row.extend_from_slice(b"synthetic-token");
        assert_eq!(
            credential(&row, &[1; 32], Some(&hash)),
            Some("synthetic-token")
        );
        assert!(credential(&row, &[2; 32], Some(&hash)).is_none());
        assert!(credential(&row, &[1; 32], Some(&fingerprint(&[a]))).is_none());
        assert!(credential(&row[..60], &[1; 32], Some(&hash)).is_none());
        for ip in [
            Ipv4Addr::LOCALHOST,
            Ipv4Addr::new(169, 254, 1, 1),
            Ipv4Addr::new(100, 64, 0, 1),
        ] {
            assert!(checked_ips([ip, a].into_iter(), true).is_err());
        }
        let home = Ipv4Addr::new(192, 168, 1, 3);
        assert!(checked_ips([home].into_iter(), false).is_err());
        assert_eq!(checked_ips([home].into_iter(), true).unwrap(), [home]);
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[tokio::test]
    async fn changed_request_revokes_vault_before_dns_or_network() {
        let id = format!("qd-fixture-{}", std::process::id());
        let name = target(&id).unwrap();
        let dir = std::env::temp_dir().join(&id);
        std::fs::create_dir(&dir).unwrap();
        struct Cleanup(String, std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = credentials::clear(&self.0);
                let _ = std::fs::remove_dir_all(&self.1);
            }
        }
        let _cleanup = Cleanup(name.clone(), dir.clone());
        let mut cfg = json!({"id":id,"name":"Fixture","request":{"url":"https://previous.invalid/quota"},
            "auth":{"env":"SYNTHETIC_KEY","header":"X-API-Key"},
            "slots":[{"id":"primary","label":"Quota","used":{"path":["used"],"unit":"percent"}}]});
        let mut entry = vec![];
        entry.extend_from_slice(&custom_source::parse(&cfg).unwrap().request_identity());
        entry.extend_from_slice(&fingerprint(&[Ipv4Addr::new(8, 8, 8, 8)]));
        entry.extend_from_slice(b"never-send");
        credentials::set_blob(&name, &entry).unwrap();
        cfg["request"]["url"] = json!("https://changed.invalid/quota");
        std::fs::write(
            dir.join("extra-providers.json"),
            serde_json::to_vec(&json!([cfg])).unwrap(),
        )
        .unwrap();
        let rev = custom_source::parse(&cfg).unwrap().revision;
        let service = ExtraService::default();
        let draft = json!({"mode":"manual", "address":"http://127.0.0.1:12345"});
        assert_eq!(
            service
                .test_network(&dir, &id, &rev, &draft)
                .await
                .unwrap_err(),
            REAUTHORIZE
        );
        assert!(credentials::get_blob(&name).unwrap().is_some());
        assert_eq!(
            service.network_settings(&dir, &id, &rev).unwrap()["mode"],
            "direct"
        );
        assert_eq!(
            service.refresh(&dir, &id, &rev).await.unwrap_err(),
            REAUTHORIZE
        );
        assert!(credentials::get_blob(&name).unwrap().is_none());
    }

    #[test]
    fn reserved_targets_cannot_alias_builtin_credentials() {
        for target_id in ["", "glm", "codex", "constructor", "x/secret", "X"] {
            assert!(target(target_id).is_err());
        }
        assert_eq!(target("s1").unwrap(), format!("{VAULT}s1"));
    }
}
