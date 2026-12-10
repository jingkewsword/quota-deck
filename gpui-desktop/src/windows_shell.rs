//! Keep taskbar/tray lifetime and Win32 window styles out of the quota core.
use gpui_kit::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    path::PathBuf,
};
use tokio::sync::mpsc::{self, UnboundedReceiver};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem},
};
use windows_sys::Win32::{
    Foundation::{GetLastError, HWND, SetLastError},
    Graphics::Dwm::{DWMWA_BORDER_COLOR, DwmSetWindowAttribute},
    UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW, HWND_NOTOPMOST, HWND_TOPMOST, IsWindowVisible,
        SW_HIDE, SW_RESTORE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
        SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, ShowWindow, WS_EX_TOPMOST,
        WS_THICKFRAME,
    },
};

pub(crate) enum TrayAction {
    Open,
    Refresh,
    Quit,
}

pub(crate) fn create_tray() -> Result<(TrayIcon, UnboundedReceiver<TrayAction>), &'static str> {
    let bytes = include_bytes!("../../assets/icon.png");
    let icon = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
        .map_err(|_| "无法读取托盘图标")?
        .resize_exact(32, 32, image::imageops::FilterType::Lanczos3)
        .into_rgba8();
    let icon = Icon::from_rgba(icon.into_raw(), 32, 32).map_err(|_| "无法创建托盘图标")?;
    let menu = Menu::new();
    let open = MenuItem::with_id("qd.show", "显示面板", true, None);
    let refresh = MenuItem::with_id("qd.refresh", "刷新", true, None);
    let quit = MenuItem::with_id("qd.quit", "退出", true, None);
    menu.append_items(&[&open, &refresh, &quit])
        .map_err(|_| "无法创建托盘菜单")?;
    let (tx, rx) = mpsc::unbounded_channel();
    let menu_tx = tx.clone();
    // Run handlers on the native Windows event thread, then notify GPUI
    // asynchronously. No polling loop runs when the widget is idle.
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |ev: MenuEvent| {
        let action = match ev.id.as_ref() {
            "qd.show" => TrayAction::Open,
            "qd.refresh" => TrayAction::Refresh,
            "qd.quit" => TrayAction::Quit,
            _ => return,
        };
        let _ = menu_tx.send(action);
    })));
    TrayIconEvent::set_event_handler(Some(move |ev| {
        if let TrayIconEvent::Click {
            id,
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = ev
        {
            if id.as_ref() == "quota-deck-gpui" {
                let _ = tx.send(TrayAction::Open);
            }
        }
    }));
    let tray = TrayIconBuilder::new()
        .with_id("quota-deck-gpui")
        .with_tooltip("Quota Deck")
        .with_icon(icon)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()
        .map_err(|_| "Windows 托盘不可用")?;
    Ok((tray, rx))
}

fn hwnd(window: &Window) -> Option<HWND> {
    let RawWindowHandle::Win32(h) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
        return None;
    };
    Some(h.hwnd.get() as HWND)
}
pub(crate) fn hide_frame_border(window: &Window) {
    let Some(h) = hwnd(window) else { return };
    // Win11 color sentinel removes the DWM border without removing the
    // invisible WS_THICKFRAME resize hit area. Older systems ignore it.
    const DWMWA_COLOR_NONE: u32 = 0xffff_fffe;
    unsafe {
        let _ = DwmSetWindowAttribute(
            h, DWMWA_BORDER_COLOR as u32, (&DWMWA_COLOR_NONE as *const u32).cast(),
            std::mem::size_of::<u32>() as u32,
        );
    }
}
pub(crate) fn topmost(window: &Window, on: bool) -> bool {
    let Some(h) = hwnd(window) else {
        return false;
    };
    // Only our own GPUI window, and the change neither moves nor activates it.
    unsafe {
        SetWindowPos(
            h,
            if on { HWND_TOPMOST } else { HWND_NOTOPMOST },
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        ) != 0
    }
}
pub(crate) fn is_topmost(window: &Window) -> bool {
    hwnd(window)
        .is_some_and(|h| unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0 })
}
pub(crate) fn set_resizable(window: &Window, resizable: bool) -> bool {
    let Some(h) = hwnd(window) else {
        return false;
    };
    unsafe {
        let previous = GetWindowLongPtrW(h, GWL_STYLE);
        let new = if resizable {
            previous | WS_THICKFRAME as isize
        } else {
            previous & !(WS_THICKFRAME as isize)
        };
        if previous == new {
            return true;
        }
        SetLastError(0);
        if SetWindowLongPtrW(h, GWL_STYLE, new) == 0 && GetLastError() != 0 {
            return false;
        }
        let applied = SetWindowPos(
            h,
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE
                | SWP_NOSIZE
                | SWP_NOACTIVATE
                | SWP_NOOWNERZORDER
                | SWP_NOZORDER
                | SWP_FRAMECHANGED,
        ) != 0;
        hide_frame_border(window);
        applied
    }
}
pub(crate) fn hide(window: &Window) -> bool {
    let Some(h) = hwnd(window) else {
        return false;
    };
    unsafe {
        ShowWindow(h, SW_HIDE);
        IsWindowVisible(h) == 0
    }
}
pub(crate) fn restore(window: &Window) -> bool {
    let Some(h) = hwnd(window) else {
        return false;
    };
    unsafe {
        ShowWindow(h, SW_RESTORE);
    }
    window.activate_window();
    unsafe { IsWindowVisible(h) != 0 }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum CardOpacity {
    Faint,
    Light,
    #[default]
    Medium,
    High,
    Solid,
}
impl CardOpacity {
    pub(crate) fn alpha(self) -> u8 {
        match self {
            Self::Faint => 102,
            Self::Light => 153,
            Self::Medium => 209,
            Self::High => 230,
            Self::Solid => 255,
        }
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Preferences {
    pub(crate) topmost: bool,
    pub(crate) locked: bool,
    pub(crate) light: bool,
    pub(crate) chart: bool,
    pub(crate) show_balance_forecast: bool,
    pub(crate) card_opacity: CardOpacity,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            topmost: true,
            locked: false,
            light: false,
            chart: true,
            show_balance_forecast: true,
            card_opacity: CardOpacity::default(),
        }
    }
}
fn preferences_file() -> Option<PathBuf> {
    let root = PathBuf::from(std::env::var_os("APPDATA")?);
    root.is_absolute()
        .then(|| root.join("quota-deck-gpui").join("window-preferences.json"))
}
impl Preferences {
    pub(crate) fn load() -> Self {
        (|| {
            let file = std::fs::File::open(preferences_file()?).ok()?;
            let mut bytes = Vec::new();
            file.take(4097).read_to_end(&mut bytes).ok()?;
            if bytes.len() > 4096 {
                return None;
            }
            serde_json::from_slice(&bytes).ok()
        })()
        .unwrap_or_default()
    }
    pub(crate) fn save(self) -> std::io::Result<()> {
        let file = preferences_file().ok_or(std::io::ErrorKind::InvalidInput)?;
        let dir = file.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
        std::fs::create_dir_all(dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(temp.as_file_mut(), &self)?;
        temp.as_file_mut().flush()?;
        temp.persist(file).map_err(|e| e.error)?;
        Ok(())
    }
}
