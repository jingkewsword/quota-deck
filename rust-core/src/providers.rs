//! Shared built-in quota queries. This module has no dependency on either UI.
use crate::{credentials, credit_details, history_member, parse_codex, parse_glm};
use reqwest::{Client, RequestBuilder};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
const ORIGIN: &str = "https://chatgpt.com";
const CODEX: &str = "https://chatgpt.com/backend-api/wham/usage";
const CREDIT: &str = "https://chatgpt.com/backend-api/wham/rate-limit-reset-credits";
const GLM: &str = "https://open.bigmodel.cn/api/monitor/usage/quota/limit";

pub mod network;

// Legacy GLM auto route: only environment proxy rules apply.
pub fn client() -> Result<Client, reqwest::Error> {
    network::glm_client()
}

struct Auth {
    token: String,
    workspace: String,
    member: Option<String>,
}
#[derive(PartialEq, Eq)]
pub struct Scope {
    profile: PathBuf,
    workspace: String,
    member: String,
}

// Opaque to the desktop: compare owners locally, never serialize IDs or retain a token.
impl Scope {
    fn from_auth(profile: &Path, login: &Auth) -> Option<Self> {
        Some(Self {
            profile: profile.to_owned(),
            workspace: login.workspace.clone(),
            member: login.member.clone()?,
        })
    }

    pub fn is_current(&self) -> bool {
        auth().ok().is_some_and(|login| self.matches(&login))
    }

    #[cfg(windows)]
    pub fn display_key(&self) -> Option<String> {
        crate::history::display_key(&self.profile, &self.workspace, &self.member)
    }

    fn matches(&self, login: &Auth) -> bool {
        login.workspace == self.workspace && login.member.as_ref() == Some(&self.member)
    }
}

struct CachedCodex {
    scope: Scope,
    provider: Value,
}

static LAST_CODEX: Mutex<Option<CachedCodex>> = Mutex::new(None);

fn stale_codex(
    cache: &mut Option<CachedCodex>,
    scope: Option<&Scope>,
    error: &str,
) -> Option<Value> {
    if !scope.is_some_and(|scope| cache.as_ref().is_some_and(|last| last.scope == *scope)) {
        *cache = None;
        return None;
    }
    let mut previous = cache.as_ref()?.provider.clone();
    previous["error"] = json!(format!("{error}；显示上次成功数据"));
    previous["stale"] = json!(true);
    Some(previous)
}

#[derive(Debug, PartialEq)]
enum Failure {
    Retry(&'static str),
    Stale(&'static str),
    Cooldown(&'static str, u64),
    Stop(&'static str),
}

impl Failure {
    fn message(&self) -> &'static str {
        match *self {
            Self::Cooldown(message, _) => message,
            Self::Retry(message) | Self::Stale(message) | Self::Stop(message) => message,
        }
    }

    fn http(status: u16, retry_after: bool) -> Self {
        // Leave the cooldown to a later refresh when Retry-After is present.
        match status {
            401 => Self::Stop("认证失败（HTTP 401）"),
            403 => Self::Stop("访问被拒绝（HTTP 403）"),
            429 => Self::Stale("请求太频繁，请稍后重试"),
            408 | 500 | 502..=504 if !retry_after => Self::Retry("服务暂时不可用"),
            408 | 500..=599 => Self::Stale("服务暂时不可用"),
            _ => Self::Stop("服务返回错误"),
        }
    }
}

const LOGIN_CHANGED: &str = "Codex 登录已变更，请重新刷新";

fn retry_deadline(header: &str, now: u64) -> Option<u64> {
    let text = header.trim();
    if text.bytes().all(|b| b.is_ascii_digit()) {
        return now.checked_add(text.parse::<u64>().ok()?.checked_mul(1000)?);
    }
    let date = chrono::DateTime::parse_from_rfc2822(text).ok()?;
    date.timestamp_millis().try_into().ok()
}

// Only the current login's cooldown is needed. Never retain its bearer token.
struct Cooldown {
    login: [u8; 32],
    until: u64,
    message: &'static str,
}

impl Cooldown {
    fn key(a: &Auth) -> [u8; 32] {
        Sha256::new()
            .chain_update(a.workspace.len().to_be_bytes())
            .chain_update(a.workspace.as_bytes())
            .chain_update(a.token.as_bytes())
            .finalize().into()
    }

    fn applies(&self, login: &[u8; 32], now: u64) -> bool {
        &self.login == login && now < self.until
    }
}

static USAGE_COOLDOWN: Mutex<Option<Cooldown>> = Mutex::new(None);

async fn retry_usage<F: std::future::Future<Output = Result<Value, Failure>>>(
    mut request: impl FnMut() -> F,
    active: impl Fn() -> bool,
    delays: [Duration; 2],
) -> Result<Value, Failure> {
    let mut result = request().await;
    for delay in delays {
        if !matches!(result, Err(Failure::Retry(_))) {
            break;
        }
        tokio::time::sleep(delay).await;
        if !active() {
            return Err(Failure::Stop(LOGIN_CHANGED));
        }
        result = request().await;
    }
    result
}

fn still_active(a: &Auth) -> bool {
    auth().ok().is_some_and(|b| b.workspace == a.workspace && b.token == a.token && b.member == a.member)
}

pub fn clock() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
pub fn read_bounded(file: &Path, max: usize) -> std::io::Result<Vec<u8>> {
    let f = File::open(file)?;
    if !f.metadata()?.is_file() {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let mut data = Vec::new();
    f.take(max as u64 + 1).read_to_end(&mut data)?;
    if data.len() > max {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    Ok(data)
}
fn login_dir(
    deck_home: Option<PathBuf>,
    codex_home: Option<PathBuf>,
    home: impl FnOnce() -> Option<PathBuf>,
) -> Result<PathBuf, &'static str> {
    if let Some(dir) = deck_home {
        return dir.is_absolute().then(|| dir.join(".codex"))
            .ok_or("QUOTA_DECK_HOME_DIR 必须是绝对路径");
    }
    if let Some(dir) = codex_home {
        return dir.is_absolute().then_some(dir).ok_or("CODEX_HOME 必须是绝对路径");
    }
    home().filter(|dir| dir.is_absolute()).map(|dir| dir.join(".codex"))
        .ok_or("未找到用户主目录")
}

fn auth() -> Result<Auth, &'static str> {
    let dir = login_dir(
        std::env::var_os("QUOTA_DECK_HOME_DIR").map(PathBuf::from),
        std::env::var_os("CODEX_HOME").map(PathBuf::from),
        std::env::home_dir,
    )?;
    let bytes = read_bounded(&dir.join("auth.json"), 65_536)
        .map_err(|_| "未找到可用的 Codex 文件式登录")?;
    let v: Value = serde_json::from_slice(&bytes).map_err(|_| "Codex 登录文件格式不正确")?;
    let tokens = &v["tokens"];
    let token = tokens["access_token"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("缺少 Codex 登录信息")?;
    let workspace = tokens["account_id"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("缺少 Codex 账号信息")?;
    Ok(Auth {
        token: token.into(),
        workspace: workspace.into(),
        member: history_member(tokens, workspace),
    })
}
async fn fetch(req: RequestBuilder) -> Result<Value, &'static str> {
    fetch_with_encoding_policy(req, false).await
}
pub async fn fetch_with_encoding_policy(
    req: RequestBuilder,
    identity_only: bool,
) -> Result<Value, &'static str> {
    fetch_json(req, identity_only).await.map_err(|e| e.message())
}

async fn fetch_json(req: RequestBuilder, identity_only: bool) -> Result<Value, Failure> {
    let resp = req.send().await.map_err(|e| {
        if e.is_timeout() || e.is_connect() || (e.is_request() && !e.is_builder()) {
            Failure::Retry("网络请求失败或超时")
        } else {
            Failure::Stop("网络请求失败")
        }
    })?;
    checked_json(resp, identity_only).await
}

pub(crate) async fn tunnel_json(resp: reqwest::Response) -> Result<Value, &'static str> {
    checked_json(resp, true).await.map_err(|e| e.message())
}

async fn checked_json(resp: reqwest::Response, identity_only: bool) -> Result<Value, Failure> {
    if resp.status().as_u16() != 200 {
        let retry_after = resp.headers().get(reqwest::header::RETRY_AFTER);
        let failure = Failure::http(resp.status().as_u16(), retry_after.is_some());
        if let Failure::Stale(message) = failure {
            if let Some(until) = retry_after.and_then(|v| v.to_str().ok())
                .and_then(|v| retry_deadline(v, clock()))
            {
                return Err(Failure::Cooldown(message, until));
            }
        }
        return Err(failure);
    }
    read_json(resp, identity_only).await
}

async fn read_json(mut resp: reqwest::Response, identity_only: bool) -> Result<Value, Failure> {
    if identity_only
        && resp
            .headers()
            .get_all(reqwest::header::CONTENT_ENCODING)
            .iter()
            .any(|v| !v.to_str().is_ok_and(|s| s.eq_ignore_ascii_case("identity")))
    {
        return Err(Failure::Stop("额度接口返回不支持的压缩响应"));
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|_| Failure::Retry("额度响应读取失败"))? {
        if body.len() + chunk.len() > 262_144 {
            return Err(Failure::Stop("额度响应过大"));
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| Failure::Stale("响应不是有效 JSON"))
}
pub fn sample(res: Result<Value, &'static str>) -> Value {
    match res {
        Ok(data) => json!({"data":data,"dataAt":clock(),"error":null}),
        Err(error) => json!({"data":null,"error":error}),
    }
}
pub fn env_glm() -> Option<String> {
    std::env::var("GLM_API_KEY")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}
fn glm_credential() -> Result<zeroize::Zeroizing<String>, &'static str> {
    if let Some(key) = env_glm().map(zeroize::Zeroizing::new) {
        return credentials::valid(&key)
            .then_some(key)
            .ok_or("GLM_API_KEY 格式无效");
    }
    credentials::get(credentials::GLM_TARGET)
        .map_err(|_| "本机凭据读取失败")?
        .ok_or("请在设置中配置 GLM API Key，或设置 GLM_API_KEY")
}

/// Explicit connection probe. Never returns account data or a credential, and
/// does not sample Codex or append to history.
pub async fn test_glm(client: &Client) -> Result<(), &'static str> {
    let (result, _) = glm(Some(client)).await;
    if result["error"].is_null() {
        Ok(())
    } else {
        Err("GLM 连接失败，请核对配置")
    }
}

async fn glm(client: Option<&Client>) -> (Value, Option<zeroize::Zeroizing<String>>) {
    let Some(client) = client else {
        return (sample(Err("GLM 网络配置无效，请检查网络设置和代理环境变量")), None);
    };
    let key = match glm_credential() {
        Ok(key) => key,
        Err(e) => return (sample(Err(e)), None),
    };
    let result = sample(
        fetch(
            client
                .get(GLM)
                .header("Authorization", key.trim())
                .header("Accept-Language", "en-US,en"),
        )
        .await
        .and_then(|v| parse_glm(&v)),
    );
    let credential = result["error"].is_null().then_some(key);
    (result, credential)
}
async fn codex(
    profile: Result<&Path, &'static str>,
    interval: u64,
    login: &Result<Auth, &'static str>,
) -> (Result<Value, Failure>, Vec<Value>, Option<&'static str>) {
    let a = match login {
        Ok(a) => a,
        Err(e) => return (Err(Failure::Stop(e)), vec![], None),
    };
    // Snapshot the route once per refresh, including retries and credit details.
    let client = match network::for_refresh(profile) {
        Ok(client) => client,
        Err(error) => return (Err(Failure::Stale(error)), vec![], None),
    };
    let request = |url| network::request(&client, url, Some(a));
    let key = Cooldown::key(a);
    {
        let cooldown = USAGE_COOLDOWN.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(wait) = cooldown.as_ref().filter(|c| c.applies(&key, clock())) {
            return (Err(Failure::Stale(wait.message)), vec![], None);
        }
    }
    let usage = retry_usage(
        || fetch_json(request(CODEX), false),
        || still_active(a),
        [Duration::from_secs(2), Duration::from_secs(4)],
    );
    let result = tokio::time::timeout(Duration::from_secs(20), usage)
        .await
        .unwrap_or(Err(Failure::Stale("网络请求失败或超时")))
        .and_then(|v| parse_codex(&v).map_err(Failure::Stale));
    let mut data = match result {
        Ok(d) => d,
        Err(Failure::Cooldown(message, until)) if still_active(a) => {
            let mut cooldown = USAGE_COOLDOWN.lock().unwrap_or_else(|e| e.into_inner());
            *cooldown = Some(Cooldown { login: key, until, message });
            return (Err(Failure::Stale(message)), vec![], None);
        }
        Err(e) => return (Err(e), vec![], None),
    };
    if !still_active(a) {
        return (Err(Failure::Stop(LOGIN_CHANGED)), vec![], None);
    }
    #[cfg(any(windows, target_os = "macos"))]
    let fetched_at = clock();
    if data["credits"].as_f64().is_some_and(|v| v > 0.) {
        if let Ok(c) = fetch(request(CREDIT).timeout(Duration::from_secs(3))).await {
            if let Some(d) = credit_details(&c) {
                data["creditExpiries"] = json!(d);
            }
        }
    }
    if !still_active(a) {
        return (Err(Failure::Stop(LOGIN_CHANGED)), vec![], None);
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    let history: Result<Vec<Value>, &'static str> = {
        let _ = (profile, interval);
        Err("此平台暂不支持接管原版额度历史")
    };
    #[cfg(any(windows, target_os = "macos"))]
    let history = (|| {
        let member = a.member.as_deref().ok_or("未确认账户归属，不记录历史")?;
        crate::history::record(
            profile?,
            &a.workspace,
            member,
            &data,
            fetched_at,
            interval,
            || {
                auth().ok().is_some_and(|b| {
                    b.workspace == a.workspace && b.token == a.token && b.member == a.member
                })
            },
        )
        .map_err(|_| "无法安全读写额度历史；额度刷新正常")
    })();
    match history {
        Ok(rows) => (Ok(sample(Ok(data))), rows, None),
        Err(note) => (Ok(sample(Ok(data))), vec![], Some(note)),
    }
}
/// An ephemeral local pipe name and challenge, unrelated to provider keys.
#[cfg(windows)]
pub fn follow_session() -> Option<String> {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut bytes = [0u8; 32];
    SystemRandom::new().fill(&mut bytes).ok()?;
    Some(bytes.iter().map(|v| format!("{v:02x}")).collect())
}

/// Secondary clients never contact a provider or initialize a history key.
pub fn observe(profile: &Path) -> Value {
    observe_scoped(profile).0
}

pub fn observe_scoped(profile: &Path) -> (Value, Option<Scope>) {
    let note = "只读跟随 · 由其他窗口采集";
    #[cfg(any(windows, target_os = "macos"))]
    let (rows, scope) = auth().ok().and_then(|login| {
        let member = login.member.as_deref()?;
        let rows = crate::history::read_only(profile, &login.workspace, member, clock()).ok()?;
        still_active(&login).then(|| (rows, Scope::from_auth(profile, &login)))
    }).unwrap_or_default();
    #[cfg(not(any(windows, target_os = "macos")))]
    let (rows, scope) = { let _ = profile; (Vec::<Value>::new(), None) };
    let mut codex = sample(Err("暂无可读取的 Codex 历史"));
    if let Some(last) = rows.iter().max_by_key(|row| row["timestampMs"].as_u64()) {
        let mut data = last["data"].clone();
        let plan = data["planType"].as_str().unwrap_or_default().to_owned();
        if let Some(windows) = data["windows"].as_array_mut() {
            for w in windows {
                w["label"] = json!(crate::label(w["id"].as_str().unwrap_or_default(), &plan, w["periodMs"].as_u64()));
            }
        }
        codex = json!({"data":data,"dataAt":last["timestampMs"],"stale":true,"error":null});
    }
    (json!({"providers":{"codex":codex,"glm":sample(Err("等待采集端提供 GLM 数据"))},
        "history":rows,"historyNotice":note,"observer":true}), scope)
}

/// Fixed built-in endpoints only, with original history/identity guards shared by both UIs.
pub async fn refresh(
    client: Option<&Client>,
    profile: Result<&Path, &'static str>,
    interval_minutes: u64,
) -> Value {
    refresh_scoped(client, profile, interval_minutes).await.0
}

pub async fn refresh_scoped(
    client: Option<&Client>,
    profile: Result<&Path, &'static str>,
    interval_minutes: u64,
) -> (Value, Option<Scope>) {
    let interval = interval_minutes.clamp(1, 60) * 60_000;
    let login = auth();
    let ((codex, rows, note), (glm, glm_key)) =
        tokio::join!(codex(profile, interval, &login), glm(client));
    // Both reads have finished, so the two writers in this refresh cannot
    // contend for the same append lock. Do not write after a GLM key change.
    #[cfg(any(windows, target_os = "macos"))]
    let note = if let (Ok(profile), Some(key)) = (profile, glm_key) {
        if crate::history::record_glm(profile, &glm, interval, || {
            glm_credential().is_ok_and(|current| current.as_str() == key.as_str())
        })
        .is_err()
        {
            note.or(Some("无法写入 GLM 额度历史；额度刷新正常"))
        } else {
            note
        }
    } else {
        note
    };
    #[cfg(not(any(windows, target_os = "macos")))]
    drop(glm_key);
    // The GLM request can outlast Codex. Never return or cache an answer
    // for credentials that changed while this refresh was running.
    let (codex, rows, note) = recover_codex(login.as_ref().ok(), profile.ok(), codex, rows, note);
    let scope = profile.ok().zip(login.as_ref().ok())
        .and_then(|(profile, login)| Scope::from_auth(profile, login));
    (json!({"providers":{"codex":codex,"glm":glm},"history":rows,"historyNotice":note}), scope)
}

fn recover_codex(
    login: Option<&Auth>,
    profile: Option<&Path>,
    result: Result<Value, Failure>,
    rows: Vec<Value>,
    note: Option<&'static str>,
) -> (Value, Vec<Value>, Option<&'static str>) {
    let mut cache = LAST_CODEX.lock().unwrap_or_else(|poison| poison.into_inner());
    let Some(login) = login else {
        *cache = None;
        let error = result.err().map_or(LOGIN_CHANGED, |e| e.message());
        return (sample(Err(error)), Vec::new(), note);
    };
    if !still_active(login) {
        *cache = None;
        return (sample(Err("Codex 登录已变更，请重新刷新")), Vec::new(), None);
    }
    let scope = profile.and_then(|profile| Scope::from_auth(profile, login));
    let error = match result {
        Ok(provider) => {
            *cache = scope.map(|scope| CachedCodex { scope, provider: provider.clone() });
            return (provider, rows, note);
        }
        Err(Failure::Stop(error)) => {
            *cache = None;
            return (sample(Err(error)), Vec::new(), note);
        }
        Err(e) => e.message(),
    };
    let provider = stale_codex(&mut cache, scope.as_ref(), error)
        .unwrap_or_else(|| sample(Err(error)));

    // A cold start can show scoped history, but it must not present a
    // disk sample as a live reply. No key initialization or sample write.
    #[cfg(any(windows, target_os = "macos"))]
    let rows = scope.as_ref().map_or(rows, |scope|
        crate::history::read_only(&scope.profile, &scope.workspace, &scope.member, clock())
            .unwrap_or_default()
    );
    if !still_active(login) {
        *cache = None;
        return (sample(Err("Codex 登录已变更，请重新刷新")), Vec::new(), None);
    }
    (provider, rows, note)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_scope_rejects_ambiguous_logins_but_survives_token_rotation() {
        let mut login = Auth { token: "synthetic".into(), workspace: "a".into(), member: Some("1".into()) };
        let owner = Scope::from_auth(Path::new("p"), &login).unwrap();
        login.token = "rotated".into();
        assert!(owner.matches(&login));
        assert!(Some(&owner) != Scope::from_auth(Path::new("other"), &login).as_ref());
        login.workspace = "b".into();
        assert!(!owner.matches(&login));
        login.workspace = "a".into();
        login.member = Some("2".into());
        assert!(!owner.matches(&login));
        login.member = None;
        assert!(!owner.matches(&login));
        assert!(Scope::from_auth(Path::new("p"), &login).is_none());
    }

    fn scope(profile: &str, workspace: &str, member: &str) -> Scope {
        Scope { profile: profile.into(), workspace: workspace.into(), member: member.into() }
    }
    fn successful(scope: Scope) -> Option<CachedCodex> {
        Some(CachedCodex { scope, provider: json!({"data":{"windows":[]},"dataAt":123456,"error":null}) })
    }

    #[test]
    fn stale_keeps_old_sample_time_and_does_not_change_the_cached_success() {
        let mut cache = successful(scope("profile", "workspace", "member"));
        let identity = scope("profile", "workspace", "member");
        let previous = stale_codex(&mut cache, Some(&identity), "网络请求失败或超时").unwrap();
        assert_eq!(previous["dataAt"], 123456);
        assert_eq!(previous["stale"], true);
        assert!(previous["error"].as_str().unwrap().contains("上次成功"));
        assert!(cache.unwrap().provider["error"].is_null());
    }

    #[test]
    fn stale_cache_does_not_cross_identity_or_profile_changes() {
        for active in [
            None,
            Some(scope("profile", "workspace", "other")),
            Some(scope("profile", "other", "member")),
            Some(scope("other", "workspace", "member")),
        ] {
            let mut cache = successful(scope("profile", "workspace", "member"));
            assert!(stale_codex(&mut cache, active.as_ref(), "网络请求失败或超时").is_none());
            assert!(cache.is_none());
        }
    }

    #[test]
    fn login_overrides_never_fall_back_on_invalid_paths() {
        let root = std::env::temp_dir();
        let deck = root.join("deck");
        let codex = root.join("codex");
        let home = || Some(root.clone());
        assert_eq!(login_dir(Some(deck.clone()), Some(codex.clone()), home).unwrap(), deck.join(".codex"));
        assert_eq!(login_dir(None, Some(codex.clone()), home).unwrap(), codex);
        assert_eq!(login_dir(None, None, home).unwrap(), root.join(".codex"));
        for invalid in ["", "relative"] {
            assert!(login_dir(Some(invalid.into()), Some(codex.clone()), home).is_err());
            assert!(login_dir(None, Some(invalid.into()), home).is_err());
        }
    }

    #[test]
    fn cooldown_obeys_http_dates_seconds_and_login_scope() {
        assert_eq!(retry_deadline("120", 55), Some(120_055));
        assert_eq!(retry_deadline("Sun, 06 Nov 1994 08:49:37 GMT", 0), Some(784111777000));
        assert_eq!(retry_deadline("-1", 0), None);
        assert_eq!(retry_deadline("18446744073709551615", 0), None);
        let mut auth = Auth { workspace: "one".into(), token: "fixture".into(), member: None };
        let wait = Cooldown { login: Cooldown::key(&auth), until: 42, message: "wait" };
        assert!(wait.applies(&Cooldown::key(&auth), 41));
        assert!(!wait.applies(&Cooldown::key(&auth), 42));
        auth.workspace = "two".into();
        assert!(!wait.applies(&Cooldown::key(&auth), 41));
        auth.workspace = "one".into();
        auth.token = "different".into();
        assert!(!wait.applies(&Cooldown::key(&auth), 41));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn retries_are_bounded_and_stop_on_login_change_or_cooldown() {
        for status in [401, 403] {
            assert!(matches!(Failure::http(status, false), Failure::Stop(_)));
        }
        for status in [408, 500, 502, 503, 504] {
            assert!(matches!(Failure::http(status, false), Failure::Retry(_)));
            assert!(matches!(Failure::http(status, true), Failure::Stale(_)));
        }
        for (status, active, expected) in [(503, true, 3), (503, false, 1), (429, true, 1), (401, true, 1)] {
            let mut calls = 0;
            let error = retry_usage(
                || {
                    calls += 1;
                    std::future::ready(Err(Failure::http(status, false)))
                },
                || active,
                [Duration::ZERO; 2],
            ).await.unwrap_err();
            assert_eq!(calls, expected);
            if !active {
                assert_eq!(error, Failure::Stop(LOGIN_CHANGED));
            }
        }
    }
}
