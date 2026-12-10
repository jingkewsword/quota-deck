#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(not(feature = "desktop"))]
fn main() {}

#[cfg(feature = "desktop")]
mod shell;

#[cfg(feature = "desktop")]
mod desktop {
    use quota_deck_rust::{credit_details, history_key, parse_codex, parse_glm};
    use reqwest::{Client, RequestBuilder};
    use serde_json::{json, Value};
    use std::{
        fs::{File, OpenOptions},
        io::{Read, Write},
        path::Path,
        sync::atomic::{AtomicBool, Ordering},
        time::{Duration, SystemTime, UNIX_EPOCH},
    };
    use tauri::Manager;

    const ORIGIN: &str = "https://chatgpt.com";
    const CODEX: &str = "https://chatgpt.com/backend-api/wham/usage";
    const CREDIT: &str = "https://chatgpt.com/backend-api/wham/rate-limit-reset-credits";
    const GLM: &str = "https://open.bigmodel.cn/api/monitor/usage/quota/limit";
    const HISTORY_LIMIT: usize = 4 * 1024 * 1024;
    const HISTORY_AGE: u64 = 28 * 24 * 60 * 60 * 1000;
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
        scope: Option<String>,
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
            scope: history_key(tokens, workspace),
        })
    }
    async fn fetch(req: RequestBuilder) -> Result<Value, &'static str> {
        let mut resp = req.send().await.map_err(|_| "网络请求失败或超时")?;
        match resp.status().as_u16() {
            200 => (),
            401 => return Err("认证失败（HTTP 401）"),
            403 => return Err("访问被拒绝（HTTP 403）"),
            429 => return Err("请求太频繁，请稍后重试"),
            _ => return Err("服务返回错误"),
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
    async fn glm(client: &Client) -> Value {
        let key = std::env::var("GLM_API_KEY").unwrap_or_default();
        if key.trim().is_empty() {
            return sample(Err("请设置 GLM_API_KEY 后重新启动"));
        }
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
    fn store_history(path: &Path, datum: &Value, interval: u64) -> std::io::Result<Vec<Value>> {
        let now = clock();
        let cutoff = now.saturating_sub(HISTORY_AGE);
        let record = json!({"provider":"codex","timestampMs":now,"sampleIntervalMs":interval,"data":{"windows":datum["windows"]}});
        let dir = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
        std::fs::create_dir_all(dir)?;
        let bytes = match read_bounded(path, HISTORY_LIMIT) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        let mut records: Vec<Value> = bytes
            .split(|b| *b == b'\n')
            .filter(|b| b.len() <= 1024)
            .filter_map(|line| {
                let v: Value = serde_json::from_slice(line).ok()?;
                let t = v["timestampMs"].as_u64()?;
                (t >= cutoff && t <= now).then_some(v)
            })
            .collect();
        // Keep bounded on-disk history, including after manual refresh bursts.
        // Never overwrite the Electron profile, even for the same logged-in account.
        if records.last().is_none_or(|v| {
            v["timestampMs"]
                .as_u64()
                .is_some_and(|t| now.saturating_sub(t) >= 30_000)
        }) {
            let line = format!("{record}\n");
            if bytes.len() + line.len() <= HISTORY_LIMIT {
                OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)?
                    .write_all(line.as_bytes())?;
            } else {
                let fork = path.with_extension(format!("tmp-{}-{now}", std::process::id()));
                let result = (|| -> std::io::Result<()> {
                    let mut f = OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&fork)?;
                    for v in records
                        .iter()
                        .skip(records.len().saturating_sub(3200))
                        .chain(std::iter::once(&record))
                    {
                        writeln!(f, "{v}")?;
                    }
                    f.sync_all()?;
                    drop(f);
                    std::fs::rename(&fork, path)
                })();
                if result.is_err() {
                    let _ = std::fs::remove_file(&fork);
                }
                result?;
            }
            records.push(record);
        }
        // Charts are computed using upstream JS. Send only chart fields, never the account key.
        Ok(records
            .into_iter()
            .filter_map(|r| {
                let windows: Vec<_> = r["data"]["windows"]
                    .as_array()?
                    .iter()
                    .filter_map(|w| {
                        Some(
                            json!({"id":w["id"].as_str()?,"usedPercent":w["usedPercent"].as_f64()?,
                    "resetAt":w["resetAt"].as_u64()?,"periodMs":w["periodMs"].as_u64()?}),
                        )
                    })
                    .collect();
                Some(
                    json!({"provider":"codex","timestampMs":r["timestampMs"].as_u64()?,
                "sampleIntervalMs":r["sampleIntervalMs"].as_u64()?,"data":{"windows":windows}}),
                )
            })
            .collect())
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
        if data["credits"].as_f64().is_some_and(|v| v > 0.) {
            if let Ok(c) = fetch(request(CREDIT).timeout(Duration::from_secs(3))).await {
                if let Some(d) = credit_details(&c) {
                    data["creditExpiries"] = json!(d);
                }
            }
        }
        let valid = auth().ok().is_some_and(|b| {
            b.workspace == a.workspace && b.token == a.token && b.scope == a.scope
        });
        if !valid {
            return (sample(Err("Codex 登录已变更，请重新刷新")), vec![], None);
        }
        let history = a.scope.as_ref().and_then(|k| {
            app.path()
                .app_local_data_dir()
                .ok()
                .map(|dir| dir.join("codex-history-v1").join(format!("{k}.jsonl")))
        });
        match history {
            None => (sample(Ok(data)), vec![], Some("未确认账户归属，不记录历史")),
            Some(path) => match store_history(&path, &data, interval) {
                Ok(rows) => (sample(Ok(data)), rows, None),
                Err(_) => (sample(Ok(data)), vec![], Some("历史暂不可用；额度刷新正常")),
            },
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
                    b.workspace == a.workspace && b.token == a.token && b.scope == a.scope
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
            .invoke_handler(tauri::generate_handler![refresh, renderer_ready])
            .run(tauri::generate_context!())
            .expect("start Quota Deck Rust");
    }
}

#[cfg(feature = "desktop")]
fn main() {
    desktop::run();
}
