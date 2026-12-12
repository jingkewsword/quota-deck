//! Shared built-in quota queries. This module has no dependency on either UI.
use crate::{credentials, credit_details, history_member, parse_codex, parse_glm};
use reqwest::{Client, RequestBuilder};
use serde_json::{json, Value};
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

pub fn client() -> Result<Client, reqwest::Error> {
    Client::builder()
        .timeout(Duration::from_secs(12))
        .redirect(reqwest::redirect::Policy::none())
        .build()
}

struct Auth {
    token: String,
    workspace: String,
    member: Option<String>,
}
#[derive(PartialEq, Eq)]
struct Scope {
    profile: PathBuf,
    workspace: String,
    member: String,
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

fn retryable_codex(error: &str) -> bool {
    matches!(error,
        "网络请求失败或超时" | "请求太频繁，请稍后重试" | "服务暂时不可用" |
        "额度响应读取失败" | "响应不是有效 JSON" | "未获取到配额数据"
    )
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
fn auth() -> Result<Auth, &'static str> {
    let dir = match std::env::var_os("CODEX_HOME") {
        Some(p) if Path::new(&p).is_absolute() => p.into(),
        Some(_) => return Err("CODEX_HOME 必须是绝对路径"),
        None => std::env::home_dir()
            .ok_or("未找到用户主目录")?
            .join(".codex"),
    };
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
    let mut resp = req.send().await.map_err(|_| "网络请求失败或超时")?;
    match resp.status().as_u16() {
        200 => (),
        401 => return Err("认证失败（HTTP 401）"),
        403 => return Err("访问被拒绝（HTTP 403）"),
        429 => return Err("请求太频繁，请稍后重试"),
        500..=599 => return Err("服务暂时不可用"),
        _ => return Err("服务返回错误"),
    }
    if identity_only
        && resp
            .headers()
            .get_all(reqwest::header::CONTENT_ENCODING)
            .iter()
            .any(|v| !v.to_str().is_ok_and(|s| s.eq_ignore_ascii_case("identity")))
    {
        return Err("额度接口返回不支持的压缩响应");
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|_| "额度响应读取失败")? {
        if body.len() + chunk.len() > 262_144 {
            return Err("额度响应过大");
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| "响应不是有效 JSON")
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
        .map_err(|_| "Windows 凭据读取失败")?
        .ok_or("请在设置中配置 GLM API Key，或设置 GLM_API_KEY")
}

/// Explicit connection probe. Never returns account data or a credential, and
/// does not sample Codex or append to history.
pub async fn test_glm(client: &Client) -> Result<(), &'static str> {
    let (result, _) = glm(client).await;
    if result["error"].is_null() {
        Ok(())
    } else {
        Err("GLM 连接失败，请核对配置")
    }
}

async fn glm(client: &Client) -> (Value, Option<zeroize::Zeroizing<String>>) {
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
    client: &Client,
    profile: Result<&Path, &'static str>,
    interval: u64,
    login: &Result<Auth, &'static str>,
) -> (Value, Vec<Value>, Option<&'static str>) {
    let a = match login {
        Ok(a) => a,
        Err(e) => return (sample(Err(e)), vec![], None),
    };
    let request = |url| {
        client
            .get(url)
            .bearer_auth(&a.token)
            .header("ChatGPT-Account-Id", &a.workspace)
            .header("User-Agent", "Mozilla/5.0")
            .header("Accept", "application/json")
            .header("Origin", ORIGIN)
            .header("Referer", "https://chatgpt.com/")
    };
    let mut data = match fetch(request(CODEX)).await.and_then(|v| parse_codex(&v)) {
        Ok(d) => d,
        Err(e) => return (sample(Err(e)), vec![], None),
    };
    #[cfg(windows)]
    let fetched_at = clock();
    if data["credits"].as_f64().is_some_and(|v| v > 0.) {
        if let Ok(c) = fetch(request(CREDIT).timeout(Duration::from_secs(3))).await {
            if let Some(d) = credit_details(&c) {
                data["creditExpiries"] = json!(d);
            }
        }
    }
    if !still_active(a) {
        return (sample(Err("Codex 登录已变更，请重新刷新")), vec![], None);
    }
    #[cfg(not(windows))]
    let history: Result<Vec<Value>, &'static str> = {
        let _ = (profile, interval);
        Err("此平台暂不支持接管原版额度历史")
    };
    #[cfg(windows)]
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
        .map_err(|_| "无法安全读写原版额度历史；额度刷新正常")
    })();
    match history {
        Ok(rows) => (sample(Ok(data)), rows, None),
        Err(note) => (sample(Ok(data)), vec![], Some(note)),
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
    let note = "只读跟随 · 由其他窗口采集";
    #[cfg(windows)]
    let rows = auth().ok().and_then(|login| {
        let member = login.member.as_deref()?;
        let rows = crate::history::read_only(profile, &login.workspace, member, clock()).ok()?;
        still_active(&login).then_some(rows)
    }).unwrap_or_default();
    #[cfg(not(windows))]
    let rows = { let _ = profile; Vec::<Value>::new() };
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
    json!({"providers":{"codex":codex,"glm":sample(Err("等待采集端提供 GLM 数据"))},
        "history":rows,"historyNotice":note,"observer":true})
}

/// Fixed built-in endpoints only, with original history/identity guards shared by both UIs.
pub async fn refresh(
    client: &Client,
    profile: Result<&Path, &'static str>,
    interval_minutes: u64,
) -> Value {
    let interval = interval_minutes.clamp(1, 60) * 60_000;
    let login = auth();
    let ((codex, rows, note), (glm, glm_key)) =
        tokio::join!(codex(client, profile, interval, &login), glm(client));
    // Both reads have finished, so the two writers in this refresh cannot
    // contend for the same append lock. Do not write after a GLM key change.
    #[cfg(windows)]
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
    #[cfg(not(windows))]
    drop(glm_key);
    // The GLM request can outlast Codex. Never return or cache an answer
    // for credentials that changed while this refresh was running.
    let (codex, rows, note) = recover_codex(login.as_ref().ok(), profile.ok(), codex, rows, note);
    json!({"providers":{"codex":codex,"glm":glm},"history":rows,"historyNotice":note})
}

fn recover_codex(
    login: Option<&Auth>,
    profile: Option<&Path>,
    mut provider: Value,
    rows: Vec<Value>,
    note: Option<&'static str>,
) -> (Value, Vec<Value>, Option<&'static str>) {
    let mut cache = LAST_CODEX.lock().unwrap_or_else(|poison| poison.into_inner());
    let Some(login) = login else {
        *cache = None;
        return (provider, Vec::new(), note);
    };
    if !still_active(login) {
        *cache = None;
        return (sample(Err("Codex 登录已变更，请重新刷新")), Vec::new(), None);
    }
    let scope = profile.zip(login.member.as_ref()).map(|(profile, member)| Scope {
        profile: profile.into(), workspace: login.workspace.clone(), member: member.clone(),
    });
    if provider["data"].is_object() {
        *cache = scope.map(|scope| CachedCodex { scope, provider: provider.clone() });
        return (provider, rows, note);
    }
    let Some(error) = provider["error"].as_str().filter(|error| retryable_codex(error)) else {
        *cache = None;
        return (provider, Vec::new(), note);
    };
    if let Some(stale) = stale_codex(&mut cache, scope.as_ref(), error) {
        provider = stale;
    }

    // A cold start can show scoped history, but it must not present a
    // disk sample as a live reply. No key initialization or sample write.
    #[cfg(windows)]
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
    fn auth_errors_do_not_reuse_old_data() {
        assert!(retryable_codex("网络请求失败或超时"));
        assert!(retryable_codex("请求太频繁，请稍后重试"));
        assert!(!retryable_codex("认证失败（HTTP 401）"));
        assert!(!retryable_codex("访问被拒绝（HTTP 403）"));
    }
}
