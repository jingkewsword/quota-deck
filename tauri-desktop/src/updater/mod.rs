//! Updater policy. Both cached and freshly fetched manifests are untrusted.
use base64::{engine::general_purpose::STANDARD, Engine};
use semver::Version;
use serde_json::{json, Value};

#[cfg(feature = "desktop")]
mod native;
#[cfg(all(windows, feature = "portable"))]
pub(crate) mod portable;
#[cfg(feature = "desktop")]
pub(crate) use native::*;

const RELEASES: &str = "https://github.com/Moyf/quota-deck/releases";
#[cfg(feature = "desktop")]
const MANIFEST: &str = "https://github.com/Moyf/quota-deck/releases/latest/download/latest.json";
#[cfg(feature = "desktop")]
const MANIFEST_LIMIT: usize = 256 * 1024;
#[cfg(feature = "desktop")]
const PACKAGE_LIMIT: usize = 128 * 1024 * 1024;
const DAY: i64 = 86_400;
type Outcome<T> = Result<T, &'static str>;
const INVALID: &str = "更新清单无效或没有适用于此设备的安装包";
const UNSIGNED: &str = "更新包签名校验失败，未安装";

fn public_key(raw: Option<&str>) -> Option<&str> {
    let key = raw?.trim();
    let text = STANDARD.decode(key).ok()?;
    minisign_verify::PublicKey::decode(std::str::from_utf8(&text).ok()?).ok()?;
    Some(key)
}

const PORTABLE: (&str, &str) = ("windows-x86_64-portable", "windows-x64-portable.exe");
fn target(os: &str, arch: &str) -> Option<(&'static str, &'static str)> {
    match (os, arch) {
        ("windows", "x86_64") if cfg!(feature = "portable") => Some(PORTABLE),
        ("windows", "x86_64") => Some(("windows-x86_64", "windows-x64-setup.exe")),
        ("macos", "aarch64") => Some(("darwin-aarch64", "macos-arm64.app.tar.gz")),
        ("macos", "x86_64") => Some(("darwin-x86_64", "macos-x64.app.tar.gz")),
        _ => None,
    }
}

fn stable(v: &str) -> Option<Version> {
    Version::parse(v)
        .ok()
        .filter(|v| v.pre.is_empty() && v.build.is_empty())
}

fn validate(
    raw: &Value,
    current: &Version,
    (platform, suffix): (&str, &str),
) -> Outcome<Option<String>> {
    let tag = raw["version"].as_str().ok_or(INVALID)?;
    let version = stable(tag.strip_prefix('v').unwrap_or(tag)).ok_or(INVALID)?;
    if version.cmp_precedence(current).is_le() {
        return Ok(None);
    }
    let file = format!("Quota-Deck-{version}-{suffix}");
    let asset = &raw["platforms"][platform];
    let url = format!("{RELEASES}/download/v{version}/{file}");
    if asset["url"] != url
        || raw.get("url").is_some()
        || !asset["signature"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
    {
        return Err(INVALID);
    }
    Ok(Some(file))
}

// Called ONLY after Update::verify authenticated the whole signature including the
// trusted comment. Prevent swapping two validly signed CPU builds of the same version.
fn matches_file(signature: &str, file: &str) -> Outcome<()> {
    let bytes = STANDARD.decode(signature).map_err(|_| UNSIGNED)?;
    let sig =
        minisign_verify::Signature::decode(std::str::from_utf8(&bytes).map_err(|_| UNSIGNED)?)
            .map_err(|_| UNSIGNED)?;
    let mut fields = sig
        .trusted_comment()
        .split('\t')
        .filter_map(|s| s.strip_prefix("file:"));
    if fields.next() == Some(file) && fields.next().is_none() {
        Ok(())
    } else {
        Err(UNSIGNED)
    }
}

fn allowed_redirect(url: &reqwest::Url, count: usize) -> bool {
    count <= 4
        && url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && match url.host_str() {
            Some("github.com") => url
                .path()
                .starts_with("/Moyf/quota-deck/releases/download/"),
            Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com") => true,
            _ => false,
        }
}

use std::sync::Arc;
use tokio::sync::Notify;

/// Accessed under the State mutex. Revoking a token also wakes a stalled fetch.
/// No previous attempt can publish progress or acquire the commit after a retry.
#[derive(Default)]
struct Download(Option<Arc<Notify>>);
impl Download {
    fn start(&mut self) -> Option<Arc<Notify>> {
        if self.0.is_some() {
            return None;
        }
        let token = Arc::new(Notify::new());
        self.0 = Some(token.clone());
        Some(token)
    }
    fn active(&self, token: &Arc<Notify>) -> bool {
        self.0.as_ref().is_some_and(|t| Arc::ptr_eq(t, token))
    }
    fn cancel(&mut self) -> bool {
        if let Some(token) = self.0.take() {
            token.notify_one();
            true
        } else {
            false
        }
    }
    fn finish(&mut self, token: &Arc<Notify>) -> bool {
        if !self.active(token) {
            return false;
        }
        self.0 = None;
        true
    }
}

// The widget owns the localStorage preferences. Only a fresh acknowledgement
// from that window can release the pending installation.
#[derive(Default)]
struct Flush(Option<(u64, tokio::sync::oneshot::Sender<bool>)>);
impl Flush {
    fn begin(&mut self, revision: u64) -> tokio::sync::oneshot::Receiver<bool> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.0 = Some((revision, tx));
        rx
    }
    fn confirm(&mut self, revision: u64, saved: bool) {
        if self.0.as_ref().is_some_and(|(id, _)| *id == revision) {
            if let Some((_, tx)) = self.0.take() {
                let _ = tx.send(saved);
            }
        }
    }
}

fn install_after_saving(
    saved: bool,
    save_layout: impl FnOnce() -> Outcome<()>,
    install: impl FnOnce() -> Outcome<()>,
) -> Outcome<()> {
    if !saved {
        return Err("无法确认显示设置已保存，已停止更新");
    }
    save_layout()?;
    install()
}

#[derive(Clone)]
struct Preferences {
    auto: bool,
    skipped: Option<String>,
    checked: Option<i64>,
    manifest: Value,
}
impl Preferences {
    fn read(v: Value) -> Self {
        Self {
            auto: v["autoCheck"].as_bool().unwrap_or(true),
            skipped: v["skippedVersion"]
                .as_str()
                .filter(|s| stable(s).is_some())
                .map(String::from),
            checked: v["checked"].as_i64(),
            manifest: v["manifest"].clone(),
        }
    }
    fn serialize(&self) -> Value {
        json!({"autoCheck":self.auto,"skippedVersion":self.skipped,"checked":self.checked,"manifest":self.manifest})
    }
    fn attempt(&self, now: i64, manual: bool) -> Option<Self> {
        (manual || self.due(now)).then(|| Self {
            checked: Some(now),
            ..self.clone()
        })
    }
    fn due(&self, now: i64) -> bool {
        self.auto
            && self
                .checked
                .is_none_or(|t| t > now || now.saturating_sub(t) >= DAY)
    }
}

#[cfg(test)]
mod tests;
