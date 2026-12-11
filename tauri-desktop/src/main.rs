#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(not(feature = "desktop"))]
fn main() {}

#[cfg(feature = "desktop")]
mod shell;
#[cfg(feature = "desktop")]
mod legacy_layout;
#[cfg(feature = "desktop")]
mod window_layout;

#[cfg(feature = "desktop")]
mod desktop {
    use quota_deck_rust::{
        credentials,
        extra_service::ExtraService,
        providers::{self, env_glm, read_bounded},
    };
    use crate::legacy_layout;
    use reqwest::Client;
    use serde_json::{json, Value};
    use std::{
        path::Path,
        sync::atomic::{AtomicBool, Ordering},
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
        let key = zeroize::Zeroizing::new(key);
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
    #[tauri::command]
    fn list_electron_sources(
        app: tauri::AppHandle,
        service: tauri::State<'_, ExtraService>,
    ) -> Result<Vec<Value>, &'static str> {
        service.list(&electron_dir(&app)?)
    }
    #[tauri::command]
    async fn inspect_extra_source(
        app: tauri::AppHandle,
        service: tauri::State<'_, ExtraService>,
        id: String,
    ) -> Result<Value, &'static str> {
        service.inspect(&electron_dir(&app)?, &id).await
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
            .authorize(&electron_dir(&app)?, &id, &revision, &binding, key)
            .await
    }
    #[tauri::command]
    async fn clear_extra_source(
        service: tauri::State<'_, ExtraService>,
        id: String,
    ) -> Result<(), &'static str> {
        service.revoke(&id).await
    }
    #[tauri::command]
    async fn refresh_extra_source(
        app: tauri::AppHandle,
        service: tauri::State<'_, ExtraService>,
        id: String,
        revision: String,
    ) -> Result<Value, &'static str> {
        service.refresh(&electron_dir(&app)?, &id, &revision).await
    }
    #[tauri::command]
    fn open_extra_website(
        app: tauri::AppHandle,
        service: tauri::State<'_, ExtraService>,
        id: String,
        revision: String,
    ) -> Result<(), &'static str> {
        let url = service.website(&electron_dir(&app)?, &id, &revision)?;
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
        #[cfg(not(windows))]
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
            .manage(ExtraService::default())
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
                inspect_extra_source,
                authorize_extra_source,
                clear_extra_source,
                open_extra_website,
                refresh_extra_source
            ])
            .run(tauri::generate_context!())
            .expect("start Quota Deck Rust");
    }
}

#[cfg(feature = "desktop")]
fn main() {
    desktop::run();
}
