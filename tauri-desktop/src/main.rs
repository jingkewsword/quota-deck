#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(any(feature = "desktop", test))]
mod charts;
#[cfg(any(feature = "desktop", test))]
mod fit;
#[cfg(any(feature = "desktop", test))]
mod weekly_report;

#[cfg(not(feature = "desktop"))]
fn main() {}

#[cfg(feature = "desktop")]
mod dock;
#[cfg(all(windows, feature = "desktop"))]
mod instance;
#[cfg(all(target_os = "macos", any(feature = "desktop", test)))]
mod mac_profile;
#[cfg(feature = "desktop")]
mod resize_hover;
#[cfg(feature = "desktop")]
mod legacy_layout;
#[cfg(feature = "desktop")]
mod settings;
#[cfg(feature = "desktop")]
mod shell;
#[cfg(feature = "desktop")]
mod window_layout;
#[cfg(any(feature = "desktop", test))]
mod updater;

#[cfg(feature = "desktop")]
mod desktop {
    use crate::{charts, legacy_layout};
    use quota_app::{Dataset, Options, supplier::Suppliers};
    use quota_deck_forecast::Mode;
    use quota_deck_rust::{
        credentials,
        extra_service::ExtraService,
        providers::{self, env_glm, read_bounded},
    };
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex};
    use std::{
        path::Path,
        sync::atomic::{AtomicBool, Ordering},
    };
    use tauri::Manager;
    pub(crate) struct AppState {
        busy: AtomicBool,
        collector: quota_app::collector::Collector,
        following: AtomicBool,
        pub(crate) snapshot: Mutex<Option<Arc<Dataset>>>,
        suppliers: Mutex<Suppliers>,
    }
    pub(crate) fn invalidate_source(app: &tauri::AppHandle, id: &str) {
        let state = app.state::<AppState>();
        if let Some(lease) = state.collector.active() {
            lease.forget(id);
        }
        if let Ok(mut cache) = state.suppliers.lock() {
            cache.remove(id);
        };
    }
    struct Busy<'a>(&'a AtomicBool);
    impl Drop for Busy<'_> {
        fn drop(&mut self) {
            self.0.store(false, Ordering::Release);
        }
    }
    #[tauri::command]
    fn glm_key_status() -> Value {
        let supported = cfg!(any(windows, target_os = "macos"));
        let stored = if supported {
            credentials::get(credentials::GLM_TARGET).map(|k| k.is_some())
        } else {
            Ok(false)
        };
        json!({"supported":supported,"environment":env_glm().is_some(),
            "vault":if cfg!(target_os = "macos") { "macOS 钥匙串" } else { "Windows 凭据管理器" },
            "saved":stored.as_ref().is_ok_and(|s| *s),"error":stored.is_err()})
    }
    #[tauri::command]
    fn save_glm_key(key: String, state: tauri::State<'_, AppState>) -> Result<(), &'static str> {
        let key = zeroize::Zeroizing::new(key);
        if !credentials::valid(key.trim()) {
            return Err("API Key 为空或格式无效");
        }
        credentials::set(credentials::GLM_TARGET, key.trim())
            .map_err(|_| "无法保存到系统凭据存储")?;
        if let Some(lease) = state.collector.active() {
            lease.forget("glm");
        }
        Ok(())
    }
    #[tauri::command]
    fn clear_glm_key(state: tauri::State<'_, AppState>) -> Result<(), &'static str> {
        credentials::clear(credentials::GLM_TARGET).map_err(|_| "无法清除本机凭据")?;
        if let Some(lease) = state.collector.active() {
            lease.forget("glm");
        }
        Ok(())
    }
    pub(crate) fn profile_dir(app: &tauri::AppHandle) -> Result<std::path::PathBuf, &'static str> {
        let profile: std::path::PathBuf = match std::env::var_os("QUOTA_DECK_USER_DATA_DIR") {
            Some(p) if Path::new(&p).is_absolute() => Ok(p.into()),
            Some(_) => Err("数据目录必须为绝对路径"),
            None => Ok(app
                .path()
                .app_local_data_dir()
                .map_err(|_| "找不到 Tauri 数据目录")?
                .join("profile")),
        }?;
        #[cfg(target_os = "macos")]
        let profile = crate::mac_profile::dedicated(
            &profile,
            &app.path().data_dir().map_err(|_| "找不到旧版数据目录")?,
        )
        .map_err(|_| "请选择独立于 Electron 的 Tauri 数据目录")?;
        Ok(profile)
    }
    #[tauri::command]
    fn read_electron_display(app: tauri::AppHandle) -> Result<Value, &'static str> {
        let electron = app.path().data_dir()
            .map_err(|_| "找不到旧版数据目录")?.join("quota-deck-community");
        let bytes = read_bounded(&electron.join("layout.json"), 64 * 1024)
            .map_err(|_| "找不到可读的旧版显示设置")?;
        legacy_layout::for_display(&bytes).ok_or("旧版显示设置格式无效")
    }
    #[tauri::command]
    fn list_electron_sources(
        app: tauri::AppHandle,
        service: tauri::State<'_, ExtraService>,
    ) -> Result<Vec<Value>, &'static str> {
        let profile = profile_dir(&app)?;
        let sources = match profile.join("extra-providers.json").try_exists() {
            Ok(false) => Vec::new(), // No declarations on first launch.
            Ok(true) => service.list(&profile)?,
            Err(_) => return Err("无法检查自定义供应商配置"),
        };
        let state = app.state::<AppState>();
        let following = state.following.load(Ordering::Acquire);
        if let Some(lease) = state.collector.active() {
            for source in &sources {
                if source["saved"] != true {
                    if let Some(id) = source["id"].as_str() {
                        lease.forget(id);
                    }
                }
            }
        }
        state
            .suppliers
            .lock()
            .map_err(|_| "供应商图表不可用")?
            .retain(|id| {
                sources
                    .iter()
                    .any(|s| s["id"] == id && (following || s["saved"] == true))
            });
        Ok(sources)
    }
    #[tauri::command]
    fn codex_network(app: tauri::AppHandle) -> Result<Value, &'static str> {
        providers::network::settings(&profile_dir(&app)?)
    }
    #[tauri::command]
    fn save_codex_network(app: tauri::AppHandle, config: Value) -> Result<Value, &'static str> {
        providers::network::save(&profile_dir(&app)?, &config)
    }
    #[tauri::command]
    async fn test_codex_network(
        app: tauri::AppHandle,
        state: tauri::State<'_, AppState>,
        config: Value,
    ) -> Result<&'static str, &'static str> {
        let dir = profile_dir(&app)?;
        let _lease = match state.collector.active() {
            Some(active) => active,
            None => quota_app::collector::Collector::default()
                .acquire(&dir)?
                .ok_or("只读跟随中，请在采集端测试连接")?,
        };
        providers::network::test(&config).await
    }
    #[tauri::command]
    fn provider_network(
        app: tauri::AppHandle,
        service: tauri::State<'_, ExtraService>,
        id: String,
        revision: String,
    ) -> Result<Value, &'static str> {
        let dir = profile_dir(&app)?;
        if id == "glm" && revision.is_empty() {
            return providers::network::glm_settings(&dir);
        }
        service.network_settings(&dir, &id, &revision)
    }
    #[tauri::command]
    async fn save_provider_network(
        app: tauri::AppHandle,
        service: tauri::State<'_, ExtraService>,
        id: String,
        revision: String,
        config: Value,
    ) -> Result<Value, &'static str> {
        let dir = profile_dir(&app)?;
        if id == "glm" && revision.is_empty() {
            return providers::network::save_glm(&dir, &config);
        }
        service.save_network(&dir, &id, &revision, &config).await
    }
    #[tauri::command]
    async fn test_provider_network(
        app: tauri::AppHandle,
        state: tauri::State<'_, AppState>,
        service: tauri::State<'_, ExtraService>,
        id: String,
        revision: String,
        config: Value,
    ) -> Result<&'static str, &'static str> {
        let dir = profile_dir(&app)?;
        let _lease = match state.collector.active() {
            Some(active) => active,
            None => quota_app::collector::Collector::default()
                .acquire(&dir)?
                .ok_or("只读跟随中，请在采集端测试连接")?,
        };
        if id == "glm" && revision.is_empty() {
            providers::network::test_glm(&config).await?;
        } else {
            service.test_network(&dir, &id, &revision, &config).await?;
        }
        Ok("connected")
    }
    #[tauri::command]
    async fn test_source(
        app: tauri::AppHandle,
        state: tauri::State<'_, AppState>,
        service: tauri::State<'_, ExtraService>,
        id: String,
        revision: String,
    ) -> Result<(), &'static str> {
        // A settings test while disconnected may borrow the lease for the
        // duration of that single request, but cannot bypass a live collector.
        let dir = profile_dir(&app)?;
        let _lease = match state.collector.active() {
            Some(active) => active,
            None => quota_app::collector::Collector::default()
                .acquire(&dir)?
                .ok_or("只读跟随中，请在采集端测试连接")?,
        };
        if id == "glm" {
            let client = providers::network::glm_for_refresh(&dir)?;
            return providers::test_glm(&client).await;
        }
        service.refresh(&dir, &id, &revision).await.map(|_| ())
    }
    #[tauri::command]
    async fn inspect_extra_source(
        app: tauri::AppHandle,
        service: tauri::State<'_, ExtraService>,
        id: String,
    ) -> Result<Value, &'static str> {
        service.inspect(&profile_dir(&app)?, &id).await
    }
    #[tauri::command]
    async fn authorize_extra_source(
        app: tauri::AppHandle,
        service: tauri::State<'_, ExtraService>,
        id: String,
        revision: String,
        binding: String,
        key: String,
    ) -> Result<(), &'static str> {
        service
            .authorize(&profile_dir(&app)?, &id, &revision, &binding, key)
            .await?;
        invalidate_source(&app, &id);
        Ok(())
    }
    #[tauri::command]
    async fn clear_extra_source(
        app: tauri::AppHandle,
        service: tauri::State<'_, ExtraService>,
        id: String,
    ) -> Result<(), &'static str> {
        service.revoke(&id).await?;
        invalidate_source(&app, &id);
        Ok(())
    }
    #[tauri::command]
    async fn refresh_extra_source(
        smooth_minutes: u16,
        weighted: quota_deck_forecast::WeightedOptions,
        show_balance: bool,
        show_rate: bool,
        interval_minutes: u64,
        app: tauri::AppHandle,
        service: tauri::State<'_, ExtraService>,
        id: String,
        revision: String,
    ) -> Result<Value, &'static str> {
        let state = app.state::<AppState>();
        if state.following.load(Ordering::Acquire) {
            return Err("只读跟随中，未查询自定义供应商");
        }
        let lease = state
            .collector
            .active()
            .ok_or("只读模式，未查询自定义供应商")?;
        let result =
            quota_app::refresh::custom(&service, &profile_dir(&app)?, &id, &revision).await;
        match &result {
            Ok(row) => lease.publish_extra(&row["source"], &row["provider"]),
            Err(_) => lease.forget(&id),
        }
        let mut cache = state.suppliers.lock().map_err(|_| "供应商图表不可用")?;
        let mut result = result.inspect_err(|_| cache.remove(&id))?;
        if !show_balance && !show_rate {
            cache.remove(&id);
            result["charts"] = json!([]);
            return Ok(result);
        }
        let mut source = result["source"].clone();
        source["display"] = json!({"balance":show_balance, "rate":show_rate});
        let dataset = cache.record(&source, &result["provider"], interval_minutes);
        drop(cache);
        result["charts"] = json!(
            dataset
                .map(|d| charts::series(d.analyze(
                    providers::clock(),
                    Options {
                        smooth_minutes,
                        weighted,
                        interval_minutes,
                        ..Default::default()
                    }
                )))
                .unwrap_or_default()
        );
        Ok(result)
    }
    #[tauri::command]
    fn open_extra_website(
        app: tauri::AppHandle,
        service: tauri::State<'_, ExtraService>,
        id: String,
        revision: String,
    ) -> Result<(), &'static str> {
        let url = service.website(&profile_dir(&app)?, &id, &revision)?;
        open_website(url)
    }

    pub(crate) fn open_website(url: String) -> Result<(), &'static str> {
        #[cfg(windows)]
        {
            use windows_sys::Win32::UI::{
                Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL,
            };
            let verb: Vec<_> = "open".encode_utf16().chain([0]).collect();
            let target: Vec<_> = url.encode_utf16().chain([0]).collect();
            // SAFETY: only the parsed, validated HTTPS URL, no extra parameters.
            let code = unsafe {
                ShellExecuteW(
                    std::ptr::null_mut(),
                    verb.as_ptr(),
                    target.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    SW_SHOWNORMAL,
                )
            };
            if code as isize <= 32 {
                return Err("无法用系统浏览器打开网站");
            }
            Ok(())
        }
        #[cfg(target_os = "macos")]
        {
            crate::settings::open_macos(std::ffi::OsStr::new(&url))
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = url;
            Err("暂不支持此平台的网站打开操作")
        }
    }
    #[tauri::command]
    async fn refresh(
        app: tauri::AppHandle,
        state: tauri::State<'_, AppState>,
        interval_minutes: u64,
        extra_display: Option<Value>,
        automatic: Option<bool>,
    ) -> Result<Value, &'static str> {
        if state.busy.swap(true, Ordering::AcqRel) {
            return Err("已有额度查询在运行");
        }
        let _guard = Busy(&state.busy);
        *state.snapshot.lock().map_err(|_| "图表不可用")? = None;
        let profile = profile_dir(&app)?;
        use quota_app::collector::Turn;
        let (lease, wait_until) =
            match state.collector.turn(&profile, automatic.unwrap_or(false))? {
                Turn::Collect(lease) => (Some(lease), None),
                Turn::Follow => (None, None),
                Turn::WaitUntil(at) => (None, Some(at)),
            };
        if state.following.swap(lease.is_none(), Ordering::AcqRel) != lease.is_none() {
            *state.suppliers.lock().map_err(|_| "供应商图表不可用")? = Suppliers::default();
        }
        let mut data = if let Some(lease) = lease {
            let client = providers::network::glm_for_refresh(&profile).ok();
            let data =
                quota_app::refresh::builtin(client.as_ref(), Ok(&profile), interval_minutes).await;
            lease.publish_builtin(&profile, &data.display["providers"], interval_minutes);
            data
        } else {
            let (mut data, rows) =
                quota_app::refresh::observe(&state.collector, &profile, wait_until).await;
            let minutes = data.display["sampleMinutes"].as_u64().unwrap_or(5);
            let overrides = extra_display.unwrap_or_default();
            let mut cache = state.suppliers.lock().map_err(|_| "供应商图表不可用")?;
            cache.retain(|id| rows.iter().any(|s| s.meta["id"] == id));
            let mut cards = Vec::new();
            for mut item in rows {
                let Some(id) = item.meta["id"].as_str().map(str::to_owned) else {
                    continue;
                };
                for key in ["balance", "rate", "daily"] {
                    if let Some(flag) = overrides[&id][key].as_bool() {
                        item.meta["display"][key] = json!(flag);
                    }
                }
                cache.record(&item.meta, &item.provider, minutes);
                cards.push(
                    json!({"id":id,"name":item.meta["name"],"display":item.meta["display"],
                    "hasWebsite":item.meta["hasWebsite"],"revision":item.meta["revision"],
                    "provider":item.provider}),
                );
            }
            data.display["followed"] = Value::Array(cards);
            data
        };
        data.display["weeklyDepth"] = json!(data.dataset.weekly_depth());
        *state.snapshot.lock().map_err(|_| "图表不可用")? = Some(data.dataset);
        Ok(data.display)
    }

    #[tauri::command]
    async fn supplier_charts(
        state: tauri::State<'_, AppState>,
        smooth_minutes: u16,
        interval_minutes: u64,
        weighted: quota_deck_forecast::WeightedOptions,
    ) -> Result<Value, &'static str> {
        let sources = state
            .suppliers
            .lock()
            .map_err(|_| "供应商图表不可用")?
            .datasets();
        tauri::async_runtime::spawn_blocking(move || {
            let options = Options {
                weighted,
                smooth_minutes,
                interval_minutes,
                ..Default::default()
            };
            let at = providers::clock();
            let mut output = json!({});
            for (id, dataset) in sources {
                output[id] = json!(charts::series(dataset.analyze(at, options)));
            }
            output
        })
        .await
        .map_err(|_| "图表计算失败")
    }

    #[tauri::command]
    async fn codex_charts(
        state: tauri::State<'_, AppState>,
        mode: Mode,
        weighted: quota_deck_forecast::WeightedOptions,
        smooth_minutes: u16,
        weekly_offset: u8,
        interval_minutes: u64,
    ) -> Result<Vec<Value>, &'static str> {
        let snapshot = state.snapshot.lock().map_err(|_| "图表不可用")?.clone();
        let Some(data) = snapshot else {
            return Ok(vec![]);
        };
        tauri::async_runtime::spawn_blocking(move || {
            charts::codex(
                &data,
                mode,
                weekly_offset,
                providers::clock(),
                interval_minutes.clamp(1, 60),
                weighted,
                smooth_minutes,
            )
        })
        .await
        .map_err(|_| "图表计算失败")
    }

    #[tauri::command]
    async fn clear_charts(
        app: tauri::AppHandle,
        state: tauri::State<'_, AppState>,
        id: Option<String>,
    ) -> Result<(), &'static str> {
        let mut suppliers = state.suppliers.lock().map_err(|_| "供应商图表不可用")?;
        if let Some(id) = id {
            suppliers.remove(&id);
        } else {
            if let Some(report) = app.get_webview_window("report") {
                let _ = report.destroy();
            }
            state.collector.disconnect();
            state.following.store(false, Ordering::Release);
            *suppliers = Suppliers::default();
            *state.snapshot.lock().map_err(|_| "图表不可用")? = None;
        }
        Ok(())
    }
    #[tauri::command]
    fn smoke_test() -> bool {
        is_smoke()
    }
    fn is_smoke() -> bool {
        std::env::args().any(|arg| arg == "--smoke-test")
    }
    #[tauri::command]
    fn renderer_ready(window: tauri::WebviewWindow) {
        if window.label() != "main" {
            return;
        }
        let app = window.app_handle();
        if is_smoke() {
            if let Some(path) = std::env::var_os("QUOTA_DECK_SMOKE_READY_FILE") {
                let root = std::env::var_os("QUOTA_DECK_USER_DATA_DIR");
                if root.as_ref().is_none_or(|root| {
                    smoke_proof(Path::new(root), Path::new(&path)).is_err()
                }) {
                    app.exit(1);
                    return;
                }
            }
            println!("QUOTA_DECK_RENDERER_READY {}", env!("CARGO_PKG_VERSION"));
            app.exit(0);
        } else {
            #[cfg(all(windows, feature = "portable"))]
            crate::updater::portable::renderer_started();
        }
    }

    fn smoke_proof(root: &Path, path: &Path) -> std::io::Result<()> {
        use std::io::Write;
        if !root.is_absolute() || path.parent() != Some(root) {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        let mut file = std::fs::File::create_new(path)?;
        #[cfg(all(windows, feature = "portable"))]
        if std::env::var_os("QUOTA_DECK_PORTABLE_PROBE").is_some() {
            file.write_all(
                concat!("QUOTA_DECK_PORTABLE_READY ", env!("CARGO_PKG_VERSION")).as_bytes(),
            )?;
            return file.sync_all();
        }
        file.write_all(concat!("QUOTA_DECK_RENDERER_READY ", env!("CARGO_PKG_VERSION")).as_bytes())?;
        file.sync_all()
    }

    pub fn run() {
        #[cfg(windows)]
        let instance = if is_smoke() {
            None
        } else {
            match crate::instance::Instance::start(crate::instance::NAME).expect("无法初始化窗口事件") {
                Some(event) => Some(event),
                None => return,
            }
        };
        let mut context = tauri::generate_context!();
        #[cfg(all(windows, feature = "portable"))]
        if is_smoke() && std::env::var_os("QUOTA_DECK_PORTABLE_PROBE").is_some() {
            for window in &mut context.config_mut().app.windows {
                window.visible = false;
            }
        }
        let builder = crate::updater::configure(&mut context)
            .setup(move |app| {
                #[cfg(target_os = "macos")]
                if !is_smoke() {
                    let profile = profile_dir(app.handle())?;
                    let Some(lease) = crate::mac_profile::acquire(&profile)? else {
                        app.handle().exit(0);
                        return Ok(());
                    };
                    app.manage(lease);
                }
                crate::updater::setup(app.handle(), is_smoke());
                super::shell::setup(app);
                #[cfg(windows)]
                if let Some(event) = instance {
                    super::shell::watch(app.handle().clone(), event);
                }
                Ok(())
            })
            .manage(super::dock::DockState::default())
            .manage(ExtraService::default())
            .manage(AppState {
                busy: AtomicBool::new(false),
                collector: Default::default(),
                following: AtomicBool::new(false),
                snapshot: Mutex::default(),
                suppliers: Mutex::default(),
            })
            .invoke_handler(tauri::generate_handler![
                crate::updater::updater_state,
                crate::updater::updater_check,
                crate::updater::updater_confirm_flush,
                crate::updater::updater_install,
                crate::updater::updater_cancel,
                crate::updater::updater_set_auto,
                crate::updater::updater_skip,
                crate::updater::updater_open_release,
                refresh,
                test_source,
                codex_network,
                save_codex_network,
                test_codex_network,
                provider_network,
                save_provider_network,
                test_provider_network,
                crate::settings::open_settings,
                crate::settings::add_source,
                crate::settings::source_draft,
                crate::settings::edit_source,
                crate::settings::delete_source,
                crate::shell::widget_menu,
                crate::dock::dock_widget,
                crate::resize_hover::watch_resize_hover,
                crate::fit::fit_widget_height,
                crate::weekly_report::open_weekly_report,
                crate::weekly_report::weekly_report_data,
                crate::weekly_report::save_weekly_png,
                crate::settings::widget_action,
                crate::settings::sync_tray,
                codex_charts,
                supplier_charts,
                clear_charts,
                smoke_test,
                renderer_ready,
                glm_key_status,
                save_glm_key,
                clear_glm_key,
                read_electron_display,
                list_electron_sources,
                inspect_extra_source,
                authorize_extra_source,
                clear_extra_source,
                open_extra_website,
                refresh_extra_source
            ]);
        #[cfg(not(target_os = "macos"))]
        builder.run(context)
            .expect("start Quota Deck Rust");
        #[cfg(target_os = "macos")]
        builder.build(context)
            .expect("start Quota Deck")
            .run(|app, event| match event {
                tauri::RunEvent::Reopen { .. } if app.try_state::<crate::mac_profile::Instance>().is_some() => {
                    super::shell::show(app);
                }
                tauri::RunEvent::ExitRequested { code: None, api, .. } if crate::updater::installing(app) => {
                    api.prevent_exit();
                }
                tauri::RunEvent::Exit if crate::updater::installing(app) => {
                    // LaunchServices starts the new process before this one terminates.
                    if let Some(instance) = app.try_state::<crate::mac_profile::Instance>() {
                        instance.release_for_restart();
                    }
                }
                tauri::RunEvent::ExitRequested { .. } if app.try_state::<crate::mac_profile::Instance>().is_some() => {
                    for label in ["main", "settings"] {
                        if let Some(window) = app.get_webview_window(label) {
                            let _ = super::shell::save(&window);
                        }
                    }
                }
                _ => {}
            });
    }
}

#[cfg(feature = "desktop")]
fn main() {
    #[cfg(all(windows, feature = "portable"))]
    updater::portable::finish_restart();
    #[cfg(windows)]
    if std::env::args_os().skip(1).any(|arg| arg == "--quit") {
        // Handle this before Tauri, the single-instance show path and any profile access.
        if std::env::args_os().len() != 2 {
            std::process::exit(2);
        }
        if let Err(err) = instance::request_quit(instance::NAME, std::time::Duration::from_secs(10)) {
            eprintln!("Quota Deck --quit: {err}");
            std::process::exit(1);
        }
        return;
    }
    desktop::run();
}
