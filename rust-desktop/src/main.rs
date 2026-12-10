#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(not(feature = "desktop"))]
fn main() {}

#[cfg(feature = "desktop")]
mod shell;

#[cfg(feature = "desktop")]
mod desktop {
    use quota_deck_rust::{
        credentials, custom_source, legacy_layout,
        providers::{self, env_glm, fetch_with_encoding_policy, read_bounded, sample},
    };
    use reqwest::Client;
    use serde_json::{json, Value};
    use std::{
        path::Path,
        sync::atomic::{AtomicBool, Ordering},
        time::Duration,
    };
    use tauri::Manager;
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
        let normalized = source.map(&raw, providers::clock())?;
        let current = extra_config(&app)?;
        if !custom_source::visible(&current)?
            .iter()
            .any(|s| s.id == id && s.revision == revision)
        {
            return Err("查询期间配置已变更，结果已丢弃");
        }
        Ok(json!({"source":source.meta(),"provider":sample(Ok(normalized))}))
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
        let profile = electron_dir(&app);
        Ok(providers::refresh(
            &state.client,
            profile.as_deref().map_err(|e| *e),
            interval_minutes,
        )
        .await)
    }
    #[tauri::command]
    fn renderer_ready(app: tauri::AppHandle) {
        if std::env::args().any(|arg| arg == "--smoke-test") {
            app.exit(0);
        }
    }

    pub fn run() {
        let client = providers::client().expect("HTTPS client");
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
