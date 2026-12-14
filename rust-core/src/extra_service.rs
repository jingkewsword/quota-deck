//! Saved supplier consent binds one Key to an exact config revision and address set.
//! No provider can use another provider's entry, a proxy, a redirect, or an
//! unreviewed DNS answer. The API exposes reviews and normalized data only.
use crate::{
    credentials,
    custom_source::{self, Source},
    providers,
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
    Ok(custom_source::visible(&config)?.into_iter().map(|s|s.meta()).collect())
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
    let url = reqwest::Url::parse(s.url).map_err(|_| "供应商地址无效")?;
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
    pub async fn refresh(
        &self,
        profile: &Path,
        id: &str,
        revision: &str,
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
        let row = credentials::get_blob(&name)
            .map_err(|_| "供应商凭据不可用，请重新授权")?
            .ok_or(MISSING)?;
        if credential(&row, &rev, None).is_none() {
            credentials::clear(&name).map_err(|_| "配置已变更且无法清除旧授权")?;
            return Err(REAUTHORIZE);
        }
        // Resolve every time; comparison and TLS pinning both use this snapshot.
        let end = endpoint(&s).await?;
        let Some(key) = credential(&row, &rev, Some(&end.fingerprint)) else {
            credentials::clear(&name).map_err(|_| "网络已变更且无法清除旧授权")?;
            return Err(REAUTHORIZE);
        };
        if !current(profile, id, revision) {
            if !same_request(profile, id, &rev) {
                credentials::clear(&name).map_err(|_| "配置已变更且无法清除旧授权")?;
            }
            return Err("配置已更新，本次结果不再使用");
        }
        let host = end.url.host_str().ok_or("供应商地址无效")?;
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .https_only(true)
            .no_proxy()
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .redirect(reqwest::redirect::Policy::none())
            .resolve(host, SocketAddr::from((end.addresses[0], 443)))
            .build()
            .map_err(|_| "供应商连接不可用")?;
        let header = Zeroizing::new(format!("{}{key}", s.prefix));
        let mut header =
            reqwest::header::HeaderValue::from_str(&header).map_err(|_| "Key 格式无效")?;
        header.set_sensitive(true);
        let response = providers::fetch_with_encoding_policy(
            client
                .get(end.url.clone())
                .header(s.header, header)
                .header("Accept", "application/json")
                .header("Accept-Encoding", "identity"),
            true,
        )
        .await;
        if !current(profile, id, revision) {
            if !same_request(profile, id, &rev) {
                credentials::clear(&name).map_err(|_| "配置已变更且无法清除旧授权")?;
            }
            return Err("配置已更新，本次结果不再使用");
        }
        let mut data = s.map(&response?, providers::clock())?;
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
        Ok(json!({"source":s.meta(),"provider":providers::sample(Ok(data))}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
