//! Native capabilities behind the upstream settings page and tray.
use crate::{desktop::electron_dir, shell};
use quota_deck_rust::extra_service::{AuthHeader, ExtraService, SlotDraft, SupplierDraft};
use serde_json::Value;
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindowBuilder};

#[tauri::command]
pub async fn open_settings(app: AppHandle) -> Result<(), &'static str> {
    if let Some(w) = app.get_webview_window("settings") {
        let _ = w.unminimize();
        let _ = w.show();
        return w.set_focus().map_err(|_| "设置窗口不可用");
    }
    let main = app.get_webview_window("main").ok_or("主窗口不可用")?;
    let popup =
        WebviewWindowBuilder::new(&app, "settings", WebviewUrl::App("settings.html".into()))
            .title("Quota Deck 设置")
            .inner_size(512., 640.)
            .min_inner_size(360., 320.)
            .visible(false)
            .resizable(true)
            .decorations(false)
            .maximizable(false)
            .skip_taskbar(true)
            .parent(&main)
            .map_err(|_| "无法绑定主窗口")?
            .build()
            .map_err(|_| "无法打开设置")?;
    if let (Ok(Some(m)), Ok(p), Ok(s)) = (
        main.current_monitor(),
        main.outer_position(),
        main.outer_size(),
    ) {
        let a = m.work_area();
        let scale = m.scale_factor();
        let width = ((512. * scale) as u32).min(a.size.width);
        let height = ((640. * scale) as u32).min(a.size.height);
        let right = a.position.x + (a.size.width - width) as i32;
        let bottom = a.position.y + (a.size.height - height) as i32;
        let gap = (8. * scale) as i32;
        let left = p.x - width as i32 - gap;
        let x = if left >= a.position.x {
            left
        } else {
            (p.x + s.width as i32 + gap).min(right)
        };
        let y = (p.y + s.height as i32 - height as i32).clamp(a.position.y, bottom);
        let _ = popup.set_size(PhysicalSize::new(width, height));
        let _ = popup.set_position(PhysicalPosition::new(x.clamp(a.position.x, right), y));
    }
    shell::restore(&popup);
    let handle = popup.clone();
    popup.on_window_event(move |e| {
        if matches!(e, tauri::WindowEvent::CloseRequested { .. }) {
            let _ = shell::save(&handle);
        }
    });
    popup.show().map_err(|_| "无法显示设置")?;
    let _ = popup.set_focus();
    Ok(())
}

#[tauri::command]
pub fn add_source(
    app: AppHandle,
    service: tauri::State<'_, ExtraService>,
    draft: Value,
) -> Result<Value, &'static str> {
    let field = |key: &str| {
        draft[key]
            .as_str()
            .filter(|v| v.len() <= 2048)
            .unwrap_or_default()
            .to_owned()
    };
    let header = match field("header").as_str() {
        "bearer" => AuthHeader::Bearer,
        "raw" => AuthHeader::Authorization,
        "api" => AuthHeader::ApiKey,
        _ => return Err("认证方式无效"),
    };
    service.add_source(
        &electron_dir(&app)?,
        &SupplierDraft {
            name: field("name"),
            url: field("url"),
            header,
            primary: SlotDraft {
                used: field("used"),
                limit: field("limit"),
                reset: field("reset"),
                hours: field("hours"),
            },
            ..Default::default()
        },
    )
}

#[tauri::command]
pub async fn widget_action(app: AppHandle, action: String) -> Result<(), &'static str> {
    let main = app.get_webview_window("main").ok_or("主窗口不可用")?;
    match action.as_str() {
        "reset" => {
            let _ = main.set_size(tauri::LogicalSize::new(390., 390.));
            let _ = main.center();
            let _ = main.show();
            let _ = shell::save(&main);
        }
        "hide" => {
            let _ = main.close();
        }
        "quit" => {
            let _ = shell::save(&main);
            if let Some(w) = app.get_webview_window("settings") {
                let _ = shell::save(&w);
            }
            app.exit(0);
        }
        #[cfg(windows)]
        "app" | "data" | "config" | "github" | "glm" => {
            use windows_sys::Win32::UI::{
                Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL,
            };
            let target = match action.as_str() {
                "glm" => std::path::PathBuf::from("https://www.bigmodel.cn/"),
                "github" => std::path::PathBuf::from("https://github.com/jingkewsword/quota-deck"),
                "app" => std::env::current_exe()
                    .ok()
                    .and_then(|p| p.parent().map(|p| p.to_owned()))
                    .ok_or("程序目录不可用")?,
                "config" => {
                    let root = electron_dir(&app)?;
                    std::fs::create_dir_all(&root).map_err(|_| "无法创建数据目录")?;
                    let path = root.join("extra-providers.json");
                    match std::fs::File::create_new(&path) {
                        Ok(mut f) => {
                            use std::io::Write;
                            f.write_all(br#"{"providers":[]}"#)
                                .map_err(|_| "无法初始化配置")?;
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                        Err(_) => return Err("无法打开配置"),
                    }
                    path
                }
                _ => electron_dir(&app)?,
            };
            use std::os::windows::ffi::OsStrExt;
            let path: Vec<u16> = target.as_os_str().encode_wide().chain([0]).collect();
            let verb: Vec<u16> = "open".encode_utf16().chain([0]).collect();
            // SAFETY: fixed destinations only, never a URL or command supplied by the webview.
            let result = unsafe {
                ShellExecuteW(
                    std::ptr::null_mut(),
                    verb.as_ptr(),
                    path.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    SW_SHOWNORMAL,
                )
            };
            if result as isize <= 32 {
                return Err("无法打开目标");
            }
        }
        _ => return Err("不支持的操作"),
    }
    Ok(())
}

#[cfg(windows)]
fn append_item(
    app: &AppHandle,
    item: &Value,
    depth: usize,
    append: &dyn Fn(&dyn tauri::menu::IsMenuItem<tauri::Wry>) -> tauri::Result<()>,
) -> tauri::Result<()> {
    use tauri::menu::{CheckMenuItem, MenuItem, Submenu};
    let label = item["label"]
        .as_str()
        .unwrap_or_default()
        .replace('&', "&&");
    let enabled = item["enabled"] == true;
    if let Some(children) = item["children"].as_array().filter(|_| depth < 3) {
        let menu = Submenu::new(app, label, enabled)?;
        for child in children.iter().take(128) {
            append_item(app, child, depth + 1, &|v| menu.append(v))?;
        }
        return append(&menu);
    }
    let Some(key) = item["key"].as_str() else {
        return Ok(());
    };
    let id = format!("action:{key}");
    if let Some(checked) = item["checked"].as_bool() {
        append(&CheckMenuItem::with_id(
            app,
            id,
            label,
            enabled,
            checked,
            None::<&str>,
        )?)
    } else {
        append(&MenuItem::with_id(app, id, label, enabled, None::<&str>)?)
    }
}

#[tauri::command]
pub async fn sync_tray(app: AppHandle, items: Vec<Value>, summary: String) -> Result<(), String> {
    #[cfg(windows)]
    if let Some(tray) = app.tray_by_id("widget") {
        use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
        let error = |_: tauri::Error| "托盘菜单不可用".to_string();
        let menu = Menu::new(&app).map_err(error)?;
        let show =
            MenuItem::with_id(&app, "show", "显示面板", true, None::<&str>).map_err(error)?;
        menu.append(&show).map_err(error)?;
        for item in items.iter().take(32) {
            if matches!(
                item["id"].as_str(),
                Some("visible" | "appearance" | "settings")
            ) {
                menu.append(&PredefinedMenuItem::separator(&app).map_err(error)?)
                    .map_err(error)?;
            }
            append_item(&app, item, 0, &|v| menu.append(v)).map_err(error)?;
        }
        tray.set_menu(Some(menu)).map_err(error)?;
        tray.set_tooltip(Some(summary)).map_err(error)?;
    }
    Ok(())
}
