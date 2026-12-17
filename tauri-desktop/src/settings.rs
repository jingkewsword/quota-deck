//! Native capabilities behind the upstream settings page and tray.
use crate::{desktop::profile_dir, shell};
use quota_deck_rust::extra_service::{AuthHeader, ExtraService, SlotDraft, SupplierDraft};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindowBuilder};

#[tauri::command]
pub async fn open_settings(app: AppHandle) -> Result<(), &'static str> {
    if let Some(w) = app.get_webview_window("settings") {
        let _ = w.unminimize();
        let _ = w.show();
        return w.set_focus().map_err(|_| "设置窗口不可用");
    }
    let main = app.get_webview_window("main").ok_or("主窗口不可用")?;
    crate::dock::expand(&main);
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

// The editor exchanges only the fields supported by the shared lossless draft.
// Missing fields must not silently disable a previously configured window.
fn parse_draft(draft: &Value) -> Result<SupplierDraft, &'static str> {
    fn field(row: &Value, key: &str) -> Result<String, &'static str> {
        row[key]
            .as_str()
            .filter(|value| value.len() <= 2048)
            .map(str::to_owned)
            .ok_or("供应商字段缺失或过长")
    }
    fn slot(row: &Value) -> Result<SlotDraft, &'static str> {
        Ok(SlotDraft {
            used: field(row, "used")?,
            limit: field(row, "limit")?,
            reset: field(row, "reset")?,
            hours: field(row, "hours")?,
        })
    }
    let optional = |key: &str| match draft.get(key) {
        Some(Value::Null) => Ok(None),
        Some(row) => slot(row).map(Some),
        None => Err("供应商窗口配置不完整"),
    };
    let header = match field(draft, "header")?.as_str() {
        "bearer" => AuthHeader::Bearer,
        "raw" => AuthHeader::Authorization,
        "api" => AuthHeader::ApiKey,
        _ => return Err("认证方式无效"),
    };
    Ok(SupplierDraft {
        name: field(draft, "name")?,
        url: field(draft, "url")?,
        allow_local: draft["allowLocal"] == true,
        header,
        primary: slot(&draft["primary"])?,
        weekly: optional("weekly")?,
        monthly: optional("monthly")?,
    })
}

fn editor_fields(draft: &SupplierDraft) -> Value {
    let slot =
        |s: &SlotDraft| json!({"used":s.used, "limit":s.limit, "reset":s.reset, "hours":s.hours});
    let header = match draft.header {
        AuthHeader::Bearer => "bearer",
        AuthHeader::Authorization => "raw",
        AuthHeader::ApiKey => "api",
    };
    let mut fields = json!({
        "name":draft.name, "url":draft.url, "header":header,
        "primary":slot(&draft.primary),
        "weekly":draft.weekly.as_ref().map(slot),
        "monthly":draft.monthly.as_ref().map(slot)
    });
    if draft.allow_local {
        fields["allowLocal"] = json!(true);
    }
    fields
}

#[tauri::command]
pub fn add_source(
    app: AppHandle,
    service: tauri::State<'_, ExtraService>,
    draft: Value,
) -> Result<Value, &'static str> {
    service.add_source(&profile_dir(&app)?, &parse_draft(&draft)?)
}

#[tauri::command]
pub fn source_draft(
    app: AppHandle,
    service: tauri::State<'_, ExtraService>,
    id: String,
    revision: String,
) -> Result<Value, &'static str> {
    let draft = service.source_draft(&profile_dir(&app)?, &id, &revision)?;
    Ok(editor_fields(&draft))
}

#[tauri::command]
pub fn edit_source(
    app: AppHandle,
    service: tauri::State<'_, ExtraService>,
    id: String,
    revision: String,
    draft: Value,
) -> Result<(), &'static str> {
    service.edit_source(&profile_dir(&app)?, &id, &revision, &parse_draft(&draft)?)?;
    crate::desktop::invalidate_source(&app, &id);
    Ok(())
}

#[tauri::command]
pub fn delete_source(
    app: AppHandle,
    service: tauri::State<'_, ExtraService>,
    id: String,
    revision: String,
) -> Result<(), &'static str> {
    service.delete_source(&profile_dir(&app)?, &id, &revision)?;
    crate::desktop::invalidate_source(&app, &id);
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) fn open_macos(target: &std::ffi::OsStr) -> Result<(), &'static str> {
    // Only called with native paths or URLs already validated by the core.
    if std::process::Command::new("/usr/bin/open")
        .arg("--")
        .arg(target)
        .status()
        .is_ok_and(|s| s.success())
    {
        Ok(())
    } else {
        Err("无法打开目标")
    }
}

#[tauri::command]
pub async fn widget_action(app: AppHandle, action: String) -> Result<(), &'static str> {
    let main = app.get_webview_window("main").ok_or("主窗口不可用")?;
    match action.as_str() {
        "reset" => {
            crate::dock::detach(&main)?;
            let _ = main.set_size(tauri::LogicalSize::new(440., 390.));
            let _ = main.center();
            #[cfg(any(windows, target_os = "macos"))]
            shell::show(&app);
            #[cfg(not(any(windows, target_os = "macos")))]
            let _ = main.show();
            shell::save(&main).map_err(|_| "窗口布局保存失败")?;
        }
        #[cfg(any(windows, target_os = "macos"))]
        "show" => shell::show(&app),
        "hide" => {
            let _ = main.close();
        }
        "quit" => shell::quit(&app),
        #[cfg(any(windows, target_os = "macos"))]
        "app" | "data" | "config" | "github" | "glm" => {
            #[cfg(windows)]
            use windows_sys::Win32::UI::{
                Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL,
            };
            let target = match action.as_str() {
                "glm" => std::path::PathBuf::from("https://www.bigmodel.cn/"),
                "github" => std::path::PathBuf::from("https://github.com/Moyf/quota-deck"),
                "app" => std::env::current_exe()
                    .ok()
                    .and_then(|p| p.parent().map(|p| p.to_owned()))
                    .ok_or("程序目录不可用")?,
                "config" => {
                    let root = profile_dir(&app)?;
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
                _ => profile_dir(&app)?,
            };
            #[cfg(target_os = "macos")]
            open_macos(target.as_os_str())?;
            #[cfg(windows)]
            {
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
        }
        _ => return Err("不支持的操作"),
    }
    Ok(())
}

#[cfg(any(windows, target_os = "macos"))]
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
        return append(&MenuItem::new(app, label, false, None::<&str>)?);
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

#[cfg(any(windows, target_os = "macos"))]
pub(crate) fn append_actions(
    app: &AppHandle,
    menu: &tauri::menu::Menu<tauri::Wry>,
    items: &[Value],
) -> tauri::Result<()> {
    use tauri::menu::PredefinedMenuItem;
    for item in items.iter().take(32) {
        if matches!(
            item["id"].as_str(),
            Some("visible" | "appearance" | "settings")
        ) {
            menu.append(&PredefinedMenuItem::separator(app)?)?;
        }
        append_item(app, item, 0, &|v| menu.append(v))?;
    }
    Ok(())
}

#[tauri::command]
pub async fn sync_tray(app: AppHandle, items: Vec<Value>, summary: String) -> Result<(), String> {
    #[cfg(any(windows, target_os = "macos"))]
    if let Some(tray) = app.tray_by_id("widget") {
        use tauri::menu::{Menu, MenuItem};
        let error = |_: tauri::Error| "托盘菜单不可用".to_string();
        let menu = Menu::new(&app).map_err(error)?;
        let show =
            MenuItem::with_id(&app, "show", "显示面板", true, None::<&str>).map_err(error)?;
        menu.append(&show).map_err(error)?;
        append_actions(&app, &menu, &items).map_err(error)?;
        tray.set_menu(Some(menu)).map_err(error)?;
        tray.set_tooltip(Some(summary)).map_err(error)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_round_trip_requires_explicit_window_removal() {
        let mut fields = json!({
            "name":"Example", "url":"https://example.org/usage", "header":"api",
            "primary":{"used":"data.0.used","limit":"data.0.limit","reset":"reset","hours":"5"},
            "weekly":{"used":"weekly","limit":"","reset":"week_reset","hours":"168"},
            "monthly":{"used":"monthly","limit":"","reset":"month_reset","hours":"720"}
        });
        let draft = parse_draft(&fields).unwrap();
        assert!(draft.preview().is_ok());
        assert_eq!(editor_fields(&draft), fields);
        fields["allowLocal"] = json!(true);
        fields["url"] = json!("http://localhost:18080/quota");
        let local = parse_draft(&fields).unwrap();
        assert!(local.preview().is_ok());
        assert_eq!(editor_fields(&local), fields);
        fields.as_object_mut().unwrap().remove("weekly");
        assert!(parse_draft(&fields).is_err());
        fields["weekly"] = Value::Null;
        assert_eq!(editor_fields(&parse_draft(&fields).unwrap()), fields);
    }
}
