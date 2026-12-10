#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(not(feature = "desktop"))]
fn main() {}

#[cfg(feature = "desktop")]
mod shell;

#[cfg(feature = "desktop")]
mod desktop {
    use quota_deck_rust::{
        credentials, credit_details, custom_source, history_member, legacy_layout, parse_codex,
        parse_glm,
    };
    use reqwest::{Client, RequestBuilder};
    use serde_json::{json, Value};
    use std::{
        fs::File,
        io::Read,
        path::Path,
        sync::atomic::{AtomicBool, Ordering},
        time::{Duration, SystemTime, UNIX_EPOCH},
    };
    use tauri::Manager;

    const ORIGIN: &str = "https://chatgpt.com";
    const CODEX: &str = "https://chatgpt.com/backend-api/wham/usage";
    const CREDIT: &str = "https://chatgpt.com/backend-api/wham/rate-limit-reset-credits";
    const GLM: &str = "https://open.bigmodel.cn/api/monitor/usage/quota/limit";
    struct AppState {
        busy: AtomicBool,
        client: Client,
    }
    struct Busy<'a>(&'a AtomicBool);
    impl Drop for Busy<'_> {
        fn drop(&mut self) {
            self.0.store(false, Ordering::Release);
        }
    }
    struct Auth {
        token: String,
        workspace: String,
        member: Option<String>,
    }
    fn clock() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64
    }
    fn read_bounded(file: &Path, max: usize) -> std::io::Result<Vec<u8>> {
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
    async fn fetch_with_encoding_policy(
        req: RequestBuilder,
        identity_only: bool,
    ) -> Result<Value, &'static str> {
        let mut resp = req.send().await.map_err(|_| "网络请求失败或超时")?;
        match resp.status().as_u16() {
            200 => (),
            401 => return Err("认证失败（HTTP 401）"),
            403 => return Err("访问被拒绝（HTTP 403）"),
            429 => return Err("请求太频繁，请稍后重试"),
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
    fn sample(res: Result<Value, &'static str>) -> Value {
        match res {
            Ok(data) => json!({"data":data,"dataAt":clock(),"error":null}),
            Err(error) => json!({"data":null,"error":error}),
        }
    }
    fn env_glm() -> Option<String> {
        std::env::var("GLM_API_KEY")
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    }
    fn glm_credential() -> Result<String, &'static str> {
        if let Some(key) = env_glm() {
            return credentials::valid(&key)
                .then_some(key)
                .ok_or("GLM_API_KEY 格式无效");
        }
        credentials::get(credentials::GLM_TARGET)
            .map_err(|_| "Windows 凭据读取失败")?
            .ok_or("请在设置中配置 GLM API Key，或设置 GLM_API_KEY")
    }
    #[tauri::command]
    fn glm_key_status() -> Value {
        let stored = if cfg!(windows) {
            credentials::get(credentials::GLM_TARGET).map(|k| k.is_some())
        } else {
            Ok(false)
        };
        json!({"supported":cfg!(windows),"environment":env_glm().is_some(),
            "saved":stored.as_ref().is_ok_and(|s| *s),"error":stored.is_err()})
    }
    #[tauri::command]
    fn save_glm_key(key: String) -> Result<(), &'static str> {
        if !credentials::valid(key.trim()) {
            return Err("API Key 为空或格式无效");
        }
        credentials::set(credentials::GLM_TARGET, key.trim())
            .map_err(|_| "无法保存到 Windows 凭据管理器")
    }
    #[tauri::command]
    fn clear_glm_key() -> Result<(), &'static str> {
        credentials::clear(credentials::GLM_TARGET).map_err(|_| "无法清除 Windows 凭据")
    }
    fn electron_dir(app: &tauri::AppHandle) -> Result<std::path::PathBuf, &'static str> {
        match std::env::var_os("QUOTA_DECK_USER_DATA_DIR") {
            Some(p) if Path::new(&p).is_absolute() => Ok(p.into()),
            Some(_) => Err("旧版数据目录必须为绝对路径"),
            None => Ok(app
                .path()
                .data_dir()
                .map_err(|_| "找不到旧版数据目录")?
                .join("quota-deck-community")),
        }
    }
    #[tauri::command]
    fn read_electron_display(app: tauri::AppHandle) -> Result<Value, &'static str> {
        let bytes = read_bounded(&electron_dir(&app)?.join("layout.json"), 64 * 1024)
            .map_err(|_| "找不到可读的旧版显示设置")?;
        legacy_layout::for_display(&bytes).ok_or("旧版显示设置格式无效")
    }
    fn extra_config(app: &tauri::AppHandle) -> Result<Value, &'static str> {
        let bytes = read_bounded(&electron_dir(app)?.join("extra-providers.json"), 128 * 1024)
            .map_err(|_| "找不到可读的原版 extra-providers.json")?;
        serde_json::from_slice(&bytes).map_err(|_| "供应商 JSON 格式有误")
    }
    #[tauri::command]
    fn list_electron_sources(app: tauri::AppHandle) -> Result<Vec<Value>, &'static str> {
        Ok(custom_source::visible(&extra_config(&app)?)?
            .iter()
            .map(|s| s.meta())
            .collect())
    }
    #[tauri::command]
    async fn query_electron_source(
        app: tauri::AppHandle,
        id: String,
        revision: String,
        key: String,
    ) -> Result<Value, &'static str> {
        use std::net::{IpAddr, SocketAddr};
        let key = key.trim();
        if !credentials::valid(key) {
            return Err("API Key 为空或格式无效");
        }
        let config = extra_config(&app)?;
        let sources = custom_source::visible(&config)?;
        let source = sources
            .iter()
            .find(|s| s.id == id && s.revision == revision)
            .ok_or("供应商配置已变更，请重新读取并核对地址")?;
        let url = reqwest::Url::parse(source.url).map_err(|_| "供应商地址无效")?;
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
        let ips: Vec<_> = dns
            .filter_map(|a| match a.ip() {
                IpAddr::V4(ip) => Some(ip),
                _ => None,
            })
            .take(65)
            .collect();
        if ips.is_empty() || ips.len() > 64 || ips.iter().any(|ip| !custom_source::public_ipv4(*ip))
        {
            return Err("此预览仅允许解析到公网 IPv4 的供应商");
        }
        let current = extra_config(&app)?;
        if !custom_source::visible(&current)?
            .iter()
            .any(|s| s.id == id && s.revision == revision)
        {
            return Err("供应商配置已变更，请重新读取并核对地址");
        }
        // No redirect or system proxy; resolve once, pin the checked IP, and
        // preserve the original host for TLS and certificate verification.
        let client = Client::builder()
            .timeout(Duration::from_secs(12))
            .https_only(true)
            .no_proxy()
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .redirect(reqwest::redirect::Policy::none())
            .resolve(host, SocketAddr::from((ips[0], 443)))
            .build()
            .map_err(|_| "供应商连接不可用")?;
        let mut auth = reqwest::header::HeaderValue::from_str(&format!("{}{key}", source.prefix))
            .map_err(|_| "API Key 格式无效")?;
        auth.set_sensitive(true);
        let raw = fetch_with_encoding_policy(
            client
                .get(url)
                .header(source.header, auth)
                .header("Accept", "application/json")
                .header("Accept-Encoding", "identity"),
            true,
        )
        .await?;
        let normalized = source.map(&raw, clock())?;
        let current = extra_config(&app)?;
        if !custom_source::visible(&current)?
            .iter()
            .any(|s| s.id == id && s.revision == revision)
        {
            return Err("查询期间配置已变更，结果已丢弃");
        }
        Ok(json!({"source":source.meta(),"provider":sample(Ok(normalized))}))
    }
    async fn glm(client: &Client) -> Value {
        let key = match glm_credential() {
            Ok(key) => key,
            Err(e) => return sample(Err(e)),
        };
        sample(
            fetch(
                client
                    .get(GLM)
                    .header("Authorization", key.trim())
                    .header("Accept-Language", "en-US,en"),
            )
            .await
            .and_then(|v| parse_glm(&v)),
        )
    }
    async fn codex(
        client: &Client,
        app: &tauri::AppHandle,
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
        let valid = auth().ok().is_some_and(|b| {
            b.workspace == a.workspace && b.token == a.token && b.member == a.member
        });
        if !valid {
            return (sample(Err("Codex 登录已变更，请重新刷新")), vec![], None);
        }
        #[cfg(not(windows))]
        let history: Result<Vec<Value>, &'static str> = {
            let _ = (app, interval);
            Err("此平台暂不支持接管原版额度历史")
        };
        #[cfg(windows)]
        let history = (|| {
            let member = a.member.as_deref().ok_or("未确认账户归属，不记录历史")?;
            quota_deck_rust::history::record(
                &electron_dir(app)?,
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
    #[tauri::command]
    async fn refresh(
        app: tauri::AppHandle,
        state: tauri::State<'_, AppState>,
        interval_minutes: u64,
    ) -> Result<Value, &'static str> {
        if state.busy.swap(true, Ordering::AcqRel) {
            return Err("已有额度查询在运行");
        }
        let _guard = Busy(&state.busy);
        let interval = interval_minutes.clamp(1, 60) * 60_000;
        let login = auth();
        let ((codex, rows, note), glm) = tokio::join!(
            codex(&state.client, &app, interval, &login),
            glm(&state.client)
        );
        // The GLM request can outlast Codex; recheck login immediately before returning.
        if let Ok(a) = login {
            if codex["data"].is_object()
                && !auth().ok().is_some_and(|b| {
                    b.workspace == a.workspace && b.token == a.token && b.member == a.member
                })
            {
                return Ok(
                    json!({"providers":{"codex":sample(Err("Codex 登录已变更，请重新刷新")),"glm":glm},"history":[]}),
                );
            }
        }
        Ok(json!({"providers":{"codex":codex,"glm":glm},"history":rows,"historyNotice":note}))
    }
    #[tauri::command]
    fn renderer_ready(app: tauri::AppHandle) {
        if std::env::args().any(|arg| arg == "--smoke-test") {
            app.exit(0);
        }
    }

    pub fn run() {
        let client = Client::builder()
            .timeout(Duration::from_secs(12))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("HTTPS client");
        tauri::Builder::default()
            .setup(|app| {
                super::shell::setup(app);
                Ok(())
            })
            .manage(AppState {
                busy: AtomicBool::new(false),
                client,
            })
            .invoke_handler(tauri::generate_handler![
                refresh,
                renderer_ready,
                glm_key_status,
                save_glm_key,
                clear_glm_key,
                read_electron_display,
                list_electron_sources,
                query_electron_source
            ])
            .run(tauri::generate_context!())
            .expect("start Quota Deck Rust");
    }
}

#[cfg(feature = "desktop")]
fn main() {
    desktop::run();
}
