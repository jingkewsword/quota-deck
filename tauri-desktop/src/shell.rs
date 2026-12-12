use crate::window_layout::Rect;
use std::{fs, io, path::PathBuf};
#[cfg(windows)]
use tauri::Emitter;
use tauri::{App, AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewWindow};

fn smoke() -> bool {
    std::env::args().any(|arg| arg == "--smoke-test")
}

fn path(app: &AppHandle, label: &str) -> Option<PathBuf> {
    (!smoke())
        .then(|| app.path().app_local_data_dir().ok())
        .flatten()
        .map(|dir| {
            dir.join(if label == "settings" {
                "settings-layout-v1.json"
            } else {
                "window-layout-v1.json"
            })
        })
}

pub(crate) fn save(window: &WebviewWindow) -> io::Result<()> {
    use std::io::Write;
    let Some(path) = path(window.app_handle(), window.label()) else {
        return Ok(());
    };
    let (Ok(position), Ok(size)) = (window.outer_position(), window.inner_size()) else {
        return Ok(());
    };
    let bounds = Rect {
        x: position.x,
        y: position.y,
        width: size.width,
        height: size.height,
    };
    let bytes = bounds.encode();
    if Rect::decode(&bytes).is_none() {
        return Ok(());
    }
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    fs::create_dir_all(parent)?;
    let temp = path.with_extension(format!("next-{}", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temp)?;
    let result = file.write_all(&bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = result.and_then(|_| fs::rename(&temp, &path));
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

pub(crate) fn restore(window: &WebviewWindow) {
    use std::io::Read;
    let Some(path) = path(window.app_handle(), window.label()) else {
        return;
    };
    let Ok(file) = fs::File::open(path) else {
        return;
    };
    if !file
        .metadata()
        .is_ok_and(|meta| meta.is_file() && meta.len() <= 512)
    {
        return;
    }
    let mut bytes = Vec::new();
    if file.take(513).read_to_end(&mut bytes).is_err() || bytes.len() > 512 {
        return;
    }
    let Some(saved) = Rect::decode(&bytes) else {
        return;
    };
    let primary = window.primary_monitor().ok().flatten();
    let mut monitors = window.available_monitors().unwrap_or_default();
    monitors.sort_by_key(|m| {
        !primary
            .as_ref()
            .is_some_and(|p| p.position() == m.position())
    });
    let bounds: Vec<_> = monitors
        .iter()
        .map(|m| {
            let work = m.work_area();
            let rect = Rect {
                x: work.position.x,
                y: work.position.y,
                width: work.size.width,
                height: work.size.height,
            };
            let dpi = m.scale_factor();
            let (w, h) = if window.label() == "settings" {
                (360., 320.)
            } else {
                (290., 140.)
            };
            (rect, ((w * dpi).ceil() as u32, (h * dpi).ceil() as u32))
        })
        .collect();
    if let Some(r) = saved.restore(&bounds) {
        let _ = window.set_position(PhysicalPosition::new(r.x, r.y));
        let _ = window.set_size(PhysicalSize::new(r.width, r.height));
    }
}

#[cfg(windows)]
fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

#[cfg(windows)]
fn tray(app: &App) -> tauri::Result<()> {
    use tauri::{
        menu::{Menu, MenuItem},
        tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    };
    let show_item = MenuItem::with_id(app, "show", "显示面板", true, None::<&str>)?;
    let refresh_item = MenuItem::with_id(app, "refresh", "立即刷新", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "退出 Quota Deck", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show_item, &refresh_item, &quit_item])?;
    let mut builder = TrayIconBuilder::with_id("widget")
        .tooltip("Quota Deck Rust Preview")
        .menu(&menu)
        .show_menu_on_left_click(false);
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    let tray = builder
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => show(app),
            "refresh" => {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.emit("quota-tray-refresh", ());
                }
            }
            "quit" => {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = save(&w);
                }
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                show(tray.app_handle());
            }
        })
        .build(app)?;
    // Store the handle; dropping the last reference removes the tray icon.
    app.manage(tray);
    Ok(())
}

// Use the same checked actions as the tray, in a native popup that can
// extend outside the transparent widget and be dismissed by the OS.
#[tauri::command]
pub async fn widget_menu(
    window: tauri::WebviewWindow,
    items: Vec<serde_json::Value>,
) -> Result<(), &'static str> {
    #[cfg(windows)]
    {
        use tauri::menu::Menu;
        if window.label() != "main" {
            return Err("仅主窗口可打开菜单");
        }
        let app = window.app_handle();
        let menu = Menu::new(app).map_err(|_| "菜单不可用")?;
        crate::settings::append_actions(app, &menu, &items).map_err(|_| "菜单不可用")?;
        window.popup_menu(&menu).map_err(|_| "菜单不可用")
    }
    #[cfg(not(windows))]
    {
        let _ = (window, items);
        Err("请使用设置窗口")
    }
}

pub fn setup(app: &mut App) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    restore(&window);
    #[cfg(windows)]
    app.on_menu_event(|app, event| {
        if let Some(key) = event.id().as_ref().strip_prefix("action:") {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.emit("quota-action", key);
            }
        }
    });
    #[cfg(windows)]
    let can_hide = tray(app).is_ok();
    #[cfg(not(windows))]
    let can_hide = false;
    let observed = window.clone();
    window.on_window_event(move |event| {
        if let tauri::WindowEvent::CloseRequested { api, .. } = event {
            let _ = save(&observed);
            if let Some(w) = observed.app_handle().get_webview_window("settings") {
                let _ = w.close();
            }
            // If the tray cannot be created, closing must still quit the app.
            if can_hide && observed.hide().is_ok() {
                api.prevent_close();
            }
        }
    });
}
