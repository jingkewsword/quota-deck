use super::*;
use std::{
    io::Write,
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};
use tauri_plugin_updater::{Update, UpdaterExt};

const KEY: Option<&str> = option_env!("QUOTA_DECK_UPDATER_PUBLIC_KEY");
const STORAGE: &str = "无法保存更新设置";
const NETWORK: &str = "连接 GitHub 失败或超时，请重试";
const UNAVAILABLE: &str = "此构建未配置更新公钥，请前往 Releases 手动更新";

pub(crate) fn configure(context: &mut tauri::Context<tauri::Wry>) -> tauri::Builder<tauri::Wry> {
    let builder = tauri::Builder::default();
    let Some(key) = public_key(KEY) else {
        return builder;
    };
    // No JS plugin permissions. Configure after packaging to keep the private
    // signing key entirely out of the platform builds.
    context.config_mut().plugins.0.insert(
        "updater".into(),
        json!({
            "pubkey":key, "endpoints":[MANIFEST], "requireSignedVersion":true,
            "windows":{"installMode":"passive"}
        }),
    );
    builder.plugin(tauri_plugin_updater::Builder::new().build())
}

#[derive(Default, PartialEq, Clone, Copy)]
enum Phase {
    #[default]
    Idle,
    Checking,
    Current,
    Available,
    Downloading,
    Installing,
    Error(&'static str),
}
impl Phase {
    fn label(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Checking => "checking",
            Self::Current => "current",
            Self::Available => "available",
            Self::Downloading => "downloading",
            Self::Installing => "installing",
            Self::Error(_) => "error",
        }
    }
    fn busy(self) -> bool {
        matches!(self, Self::Checking | Self::Downloading | Self::Installing)
    }
}

struct Candidate {
    update: Update,
    file: String,
}
struct State {
    path: Option<PathBuf>,
    prefs: Preferences,
    revision: u64,
    phase: Phase,
    candidate: Option<Candidate>,
    download: Download,
    flush: Flush,
    downloaded: usize,
    total: Option<u64>,
}
impl State {
    fn snapshot(&self) -> Value {
        let u = self.candidate.as_ref().map(|c| &c.update);
        json!({
            "portable":cfg!(all(windows,feature="portable")),
            "currentVersion":env!("CARGO_PKG_VERSION"), "revision":self.revision, "phase":self.phase.label(),
            "version":u.map(|x|&x.version), "notes":u.and_then(|x|x.body.as_ref()).map(|s|s.chars().take(2000).collect::<String>()),
            "date":u.and_then(|x|x.raw_json["pub_date"].as_str()),
            "autoCheck":self.prefs.auto, "skippedVersion":self.prefs.skipped, "downloaded":self.downloaded, "total":self.total,
            "error":if let Phase::Error(e)=self.phase {Some(e)}else{None}
        })
    }
    fn publish(&mut self, app: &AppHandle) -> Value {
        self.revision += 1;
        let result = self.snapshot();
        for label in ["main", "settings"] {
            let _ = app.emit_to(label, "updater-state", &result);
        }
        result
    }
    fn persist(&mut self, prefs: Preferences) -> Outcome<()> {
        let path = self.path.as_ref().ok_or(STORAGE)?;
        let dir = path.parent().ok_or(STORAGE)?;
        std::fs::create_dir_all(dir).map_err(|_| STORAGE)?;
        let mut f = tempfile::NamedTempFile::new_in(dir).map_err(|_| STORAGE)?;
        f.write_all(prefs.serialize().to_string().as_bytes())
            .map_err(|_| STORAGE)?;
        f.as_file().sync_all().map_err(|_| STORAGE)?;
        f.persist(path).map_err(|_| STORAGE)?;
        self.prefs = prefs;
        Ok(())
    }
}

// Never hold a state lock across await, native window calls or installation.
fn with<T>(app: &AppHandle, f: impl FnOnce(&mut State) -> T) -> T {
    let state = app.state::<Mutex<State>>();
    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut guard)
}

fn candidate(app: &AppHandle, raw: Value) -> Outcome<Option<Candidate>> {
    public_key(KEY).ok_or(UNAVAILABLE)?;
    let platform =
        target(std::env::consts::OS, std::env::consts::ARCH).ok_or("此平台暂不支持应用内更新")?;
    let Some(file) = validate(&raw, &app.package_info().version, platform)? else {
        return Ok(None);
    };
    let updater = app
        .updater_builder()
        .target(platform.0)
        .restart_after_install(true)
        // The plugin normally hides all windows and removes the tray BEFORE
        // ShellExecuteW. On failure the old process would be unreachable. We
        // save explicitly and let the plugin exit only after a successful launch.
        .on_before_exit(|| {})
        .build()
        .map_err(|_| INVALID)?;
    let update = updater
        .restore_update(raw)
        .map_err(|_| INVALID)?
        .ok_or(INVALID)?;
    if update.download_url.as_str() != format!("{RELEASES}/download/v{}/{file}", update.version)
        || update.signature
            != update.raw_json["platforms"][platform.0]["signature"]
                .as_str()
                .ok_or(INVALID)?
    {
        return Err(INVALID);
    }
    Ok(Some(Candidate { update, file }))
}

pub(crate) fn setup(app: &AppHandle, smoke: bool) {
    let path = if smoke {
        None
    } else {
        crate::desktop::profile_dir(app).ok().map(|d| {
            d.join(if cfg!(all(windows, feature = "portable")) {
                "updates-portable-v1.json"
            } else {
                "updates-v1.json"
            })
        })
    };
    let raw = path
        .as_ref()
        .and_then(|p| quota_deck_rust::providers::read_bounded(p, MANIFEST_LIMIT + 4096).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null);
    let prefs = Preferences::read(raw);
    let cached = if prefs.manifest.is_null() {
        None
    } else {
        candidate(app, prefs.manifest.clone()).ok().flatten()
    };
    app.manage(Mutex::new(State {
        path,
        prefs,
        revision: 0,
        phase: if cached.is_some() {
            Phase::Available
        } else {
            Phase::Idle
        },
        candidate: cached,
        download: Download::default(),
        flush: Flush::default(),
        downloaded: 0,
        total: None,
    }));
    if !smoke
        && public_key(KEY).is_some()
        && target(std::env::consts::OS, std::env::consts::ARCH).is_some()
    {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(30)).await;
            check(&app, false).await;
        });
    }
}

// Dedicated client: no provider credentials, headers or provider network config.
// Stream both objects with hard limits, including when Content-Length is absent.
async fn fetch(
    url: &str,
    limit: usize,
    seconds: u64,
    mut progress: impl FnMut(usize, Option<u64>),
) -> Outcome<Vec<u8>> {
    let client = reqwest::Client::builder()
        .https_only(true)
        .referer(false)
        .redirect(reqwest::redirect::Policy::custom(|a| {
            if allowed_redirect(a.url(), a.previous().len()) {
                a.follow()
            } else {
                a.stop()
            }
        }))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(seconds))
        .user_agent("Quota-Deck-Updater")
        .build()
        .map_err(|_| NETWORK)?;
    let mut response = client.get(url).send().await.map_err(|_| NETWORK)?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(if response.status() == reqwest::StatusCode::NOT_FOUND {
            "未找到更新文件，请稍后重试"
        } else {
            NETWORK
        });
    }
    let total = response.content_length();
    if total.is_some_and(|n| n > limit as u64) {
        return Err(INVALID);
    }
    let mut data = Vec::new();
    let mut sent = None;
    while let Some(chunk) = response.chunk().await.map_err(|_| NETWORK)? {
        if chunk.len() > limit - data.len() {
            return Err(INVALID);
        }
        data.extend_from_slice(&chunk);
        if sent.is_none_or(|t: Instant| t.elapsed() >= Duration::from_millis(100)) {
            progress(data.len(), total);
            sent = Some(Instant::now());
        }
    }
    if data.is_empty() || total.is_some_and(|n| data.len() as u64 != n) {
        return Err(NETWORK);
    }
    progress(data.len(), total);
    Ok(data)
}

async fn check(app: &AppHandle, manual: bool) -> Value {
    if let Some(snapshot) = with(app, |s| {
        if s.phase.busy() {
            return Some(s.snapshot());
        }
        let Some(attempt) = s.prefs.attempt(chrono::Utc::now().timestamp(), manual) else {
            return Some(s.snapshot());
        };
        if public_key(KEY).is_none() {
            s.phase = Phase::Error(UNAVAILABLE);
            return Some(s.publish(app));
        }
        // Admit once, even if the process exits mid-request or GitHub is offline.
        if let Err(err) = s.persist(attempt) {
            if !manual && s.candidate.is_some() {
                return Some(s.snapshot());
            }
            s.phase = Phase::Error(err);
            return Some(s.publish(app));
        }
        s.phase = Phase::Checking;
        s.downloaded = 0;
        s.total = None;
        s.publish(app);
        None
    }) {
        return snapshot;
    }
    let result = async {
        let data = fetch(MANIFEST, MANIFEST_LIMIT, 15, |_, _| {}).await?;
        let raw = serde_json::from_slice(&data).map_err(|_| INVALID)?;
        candidate(app, raw)
    }
    .await;
    with(app, |s| {
        match result {
            Ok(found) => {
                let mut prefs = s.prefs.clone();
                prefs.manifest = found
                    .as_ref()
                    .map(|u| u.update.raw_json.clone())
                    .unwrap_or(Value::Null);
                s.phase = if found.is_some() {
                    Phase::Available
                } else {
                    Phase::Current
                };
                s.candidate = found;
                if let Err(err) = s.persist(prefs) {
                    s.phase = Phase::Error(err)
                }
            }
            Err(_) if !manual && s.candidate.is_some() => s.phase = Phase::Available,
            Err(err) => s.phase = Phase::Error(err),
        }
        s.publish(app)
    })
}

fn settings(window: &WebviewWindow) -> Outcome<&AppHandle> {
    if window.label() != "settings" {
        return Err("请在设置中操作");
    }
    Ok(window.app_handle())
}

#[tauri::command]
pub(crate) fn updater_state(window: WebviewWindow) -> Outcome<Value> {
    if !matches!(window.label(), "settings" | "main") {
        return Err("窗口无权访问");
    }
    Ok(with(window.app_handle(), |s| s.snapshot()))
}

#[tauri::command]
pub(crate) async fn updater_check(window: WebviewWindow) -> Outcome<Value> {
    Ok(check(settings(&window)?, true).await)
}

#[tauri::command]
pub(crate) fn updater_set_auto(window: WebviewWindow, enabled: bool) -> Outcome<Value> {
    let app = settings(&window)?;
    with(app, |s| {
        if s.phase == Phase::Installing {
            return Ok(s.snapshot());
        }
        s.persist(Preferences {
            auto: enabled,
            ..s.prefs.clone()
        })?;
        Ok(s.publish(app))
    })
}

#[tauri::command]
pub(crate) fn updater_skip(window: WebviewWindow, version: String) -> Outcome<Value> {
    let app = settings(&window)?;
    with(app, |s| {
        if s.phase != Phase::Available
            || !s
                .candidate
                .as_ref()
                .is_some_and(|c| c.update.version == version)
        {
            return Ok(s.snapshot());
        }
        s.persist(Preferences {
            skipped: Some(version),
            ..s.prefs.clone()
        })?;
        Ok(s.publish(app))
    })
}

#[tauri::command]
pub(crate) async fn updater_open_release(window: WebviewWindow) -> Outcome<Value> {
    let app = settings(&window)?;
    let url = with(app, |s| match (&s.phase, &s.candidate) {
        (Phase::Available, Some(c)) => format!("{RELEASES}/tag/v{}", c.update.version),
        _ => format!("{RELEASES}/latest"),
    });
    crate::desktop::open_website(url)?;
    Ok(with(app, |s| s.snapshot()))
}

#[tauri::command]
pub(crate) fn updater_cancel(window: WebviewWindow) -> Outcome<Value> {
    let app = settings(&window)?;
    Ok(with(app, |s| {
        if s.download.cancel() {
            s.phase = Phase::Available;
            s.downloaded = 0;
            s.total = None;
            s.publish(app)
        } else {
            s.snapshot()
        }
    }))
}

pub(crate) fn installing(app: &AppHandle) -> bool {
    app.try_state::<Mutex<State>>()
        .is_some_and(|s| s.lock().is_ok_and(|s| s.phase == Phase::Installing))
}

#[tauri::command]
pub(crate) fn updater_confirm_flush(
    window: WebviewWindow,
    revision: u64,
    saved: bool,
) -> Outcome<()> {
    if window.label() != "main" {
        return Err("仅主窗口可确认设置保存");
    }
    with(window.app_handle(), |s| s.flush.confirm(revision, saved));
    Ok(())
}

async fn flush_widget(app: &AppHandle) -> bool {
    let (revision, rx) = with(app, |s| (s.revision, s.flush.begin(s.revision)));
    let saved = app.emit_to("main", "updater-flush", revision).is_ok()
        && matches!(
            tokio::time::timeout(Duration::from_secs(8), rx).await,
            Ok(Ok(true))
        );
    with(app, |s| s.flush = Flush::default());
    saved
}

fn commit(app: &AppHandle, update: Update, bytes: Vec<u8>, saved: bool) -> Outcome<()> {
    // NSIS exits the process on success. Its before-exit hook cannot veto the
    // install, so neither preference nor geometry failures may be deferred to it.
    install_after_saving(
        saved,
        || {
            let save = |window: &WebviewWindow| {
                crate::shell::save(window).map_err(|_| "无法保存窗口布局，已停止更新")
            };
            save(
                &app.get_webview_window("main")
                    .ok_or("主窗口不可用，已停止更新")?,
            )?;
            if let Some(window) = app.get_webview_window("settings") {
                save(&window)?;
            }
            Ok(())
        },
        || {
            #[cfg(all(windows, feature = "portable"))]
            return super::portable::install(&bytes, &update.version);
            #[cfg(not(all(windows, feature = "portable")))]
            update
                .install(bytes)
                .map_err(|_| "安装失败，请重试或前往 Releases 手动更新")
        },
    )?;
    #[cfg(all(windows, feature = "portable"))]
    app.exit(0);
    // NSIS /P /UPDATE /R owns relaunch on Windows; macOS must request it here.
    #[cfg(target_os = "macos")]
    app.request_restart();
    Ok(())
}

#[tauri::command]
pub(crate) async fn updater_install(window: WebviewWindow, version: String) -> Outcome<Value> {
    let app = settings(&window)?;
    let start = with(app, |s| {
        let c = s
            .candidate
            .as_ref()
            .filter(|c| s.phase == Phase::Available && c.update.version == version)?;
        let result = (c.update.clone(), c.file.clone(), s.download.start()?);
        s.phase = Phase::Downloading;
        s.publish(app);
        Some(result)
    });
    let Some((update, file, token)) = start else {
        return Ok(with(app, |s| s.snapshot()));
    };
    let download = async {
        let data = fetch(
            update.download_url.as_str(),
            PACKAGE_LIMIT,
            300,
            |done, total| {
                with(app, |s| {
                    if s.download.active(&token) {
                        s.downloaded = done;
                        s.total = total;
                        s.publish(app);
                    }
                });
            },
        )
        .await?;
        update.verify(&data).map_err(|_| UNSIGNED)?;
        matches_file(&update.signature, &file)?;
        Ok::<_, &'static str>(data)
    };
    let result = tokio::select! {
        biased;
        _ = token.notified() => return Ok(with(app, |s| s.snapshot())),
        result = download => result,
    };
    // Cancellation and the irreversible transition compete for the SAME lock.
    // An old task cannot commit or publish after cancel + a quick retry.
    let ready = with(app, |s| {
        if !s.download.finish(&token) {
            return None;
        }
        s.phase = match &result {
            Ok(_) => Phase::Installing,
            Err(err) => Phase::Error(err),
        };
        s.publish(app);
        result.ok()
    });
    if let Some(bytes) = ready {
        let saved = flush_widget(app).await;
        let handle = app.clone();
        let result =
            tauri::async_runtime::spawn_blocking(move || commit(&handle, update, bytes, saved))
                .await
                .unwrap_or(Err("安装失败，请重试"));
        if let Err(err) = result {
            return Ok(with(app, |s| {
                s.phase = Phase::Error(err);
                s.publish(app)
            }));
        }
    }
    Ok(with(app, |s| s.snapshot()))
}
