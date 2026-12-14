use crate::window_layout::Rect;
use std::{fs, io, path::PathBuf};
#[cfg(any(windows, target_os = "macos"))]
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
    // Never persist the dimensions of the miniature tab as the full widget.
    let bytes = if let Some((full, side)) = crate::dock::saved_bounds(window) {
        serde_json::json!({"version":1,"x":full.x,"y":full.y,"width":full.width,
            "height":full.height,"dockEdge":side})
        .to_string()
        .into_bytes()
    } else {
        bounds.encode()
    };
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
    crate::dock::restore(window, &bytes);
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
pub(crate) fn instance() -> io::Result<Option<std::os::windows::io::OwnedHandle>> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::{GetLastError, ERROR_ALREADY_EXISTS},
        System::Threading::{CreateEventW, SetEvent},
    };
    // An auto-reset event doubles as the per-session instance guard. A launch
    // during setup stays signalled until the first window is ready.
    let name: Vec<_> = r"Local\io.github.moyf.quota-deck-tauri.show"
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: the name is NUL terminated and CreateEventW returns an owned handle.
    let raw = unsafe { CreateEventW(std::ptr::null(), 0, 0, name.as_ptr()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    let existing = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let event = unsafe { OwnedHandle::from_raw_handle(raw) };
    if existing {
        if unsafe { SetEvent(event.as_raw_handle()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        return Ok(None);
    }
    Ok(Some(event))
}

#[cfg(windows)]
pub(crate) fn watch(app: AppHandle, event: std::os::windows::io::OwnedHandle) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::{
        Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::WaitForSingleObject,
    };
    // tray-icon handles TaskbarCreated. Reapply the window flags separately,
    // including when the WebView's timers have been suspended.
    std::thread::spawn(move || loop {
        // SAFETY: this thread owns the event for the entire wait.
        let result = unsafe { WaitForSingleObject(event.as_raw_handle(), 2000) };
        let handle = app.clone();
        if app
            .run_on_main_thread(move || match result {
                WAIT_OBJECT_0 => show(&handle),
                WAIT_TIMEOUT => {
                    if let Some(main) = handle.get_webview_window("main") {
                        maintain(&main);
                    }
                    if let Some(settings) = handle.get_webview_window("settings") {
                        let _ = settings.set_skip_taskbar(true);
                    }
                }
                _ => {}
            })
            .is_err()
            || !matches!(result, WAIT_OBJECT_0 | WAIT_TIMEOUT)
        {
            break;
        }
    });
}

#[cfg(windows)]
fn maintain(window: &WebviewWindow) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowLongW, SetWindowPos, GWL_EXSTYLE, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE,
        SWP_NOSIZE, WS_EX_TOPMOST,
    };
    let _ = window.set_skip_taskbar(true);
    // Tao caches the requested flag. Windows can drop the actual style
    // independently, so repeating set_always_on_top(true) may be a no-op.
    if !window.is_visible().unwrap_or(false) || !window.is_always_on_top().unwrap_or(false) {
        return;
    }
    if let Ok(hwnd) = window.hwnd() {
        // SAFETY: called on the UI thread for the live main window.
        unsafe {
            if GetWindowLongW(hwnd.0, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST == 0 {
                SetWindowPos(
                    hwnd.0,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                );
            }
        }
    }
}

#[cfg(any(windows, target_os = "macos"))]
pub(crate) fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        crate::dock::expand(&window);
        let _ = window.show();
        let _ = window.unminimize();
        #[cfg(windows)]
        maintain(&window);
        let _ = window.set_focus();
    }
}

#[cfg(any(windows, target_os = "macos"))]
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
        .tooltip("Quota Deck")
        .menu(&menu)
        .show_menu_on_left_click(cfg!(target_os = "macos"));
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
            if cfg!(windows)
                && matches!(
                    event,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    }
                )
            {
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
    #[cfg(any(windows, target_os = "macos"))]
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
    #[cfg(not(any(windows, target_os = "macos")))]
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
    #[cfg(any(windows, target_os = "macos"))]
    app.on_menu_event(|app, event| {
        if let Some(key) = event.id().as_ref().strip_prefix("action:") {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.emit("quota-action", key);
            }
        }
    });
    #[cfg(any(windows, target_os = "macos"))]
    let can_hide = tray(app).is_ok();
    #[cfg(not(any(windows, target_os = "macos")))]
    let can_hide = false;
    let observed = window.clone();
    window.on_window_event(move |event| {
        #[cfg(windows)]
        if matches!(event, tauri::WindowEvent::Focused(true)) {
            maintain(&observed);
        }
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
