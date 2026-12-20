//! Keep taskbar/tray lifetime and Win32 window styles out of the quota core.
use crate::{credit_view::Zoom, rate_model::DailyUsageMode};
use gpui_kit::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    io::{Read, Write},
    path::PathBuf,
};
use tokio::sync::mpsc::{self, UnboundedReceiver};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu},
};
use windows_sys::Win32::{
    Foundation::{GetLastError, HWND, POINT, SetLastError},
    Graphics::Dwm::{DWMWA_BORDER_COLOR, DWMWA_NCRENDERING_POLICY, DWMWA_SYSTEMBACKDROP_TYPE, DWMNCRP_DISABLED, DwmSetWindowAttribute},
    System::LibraryLoader::{GetModuleHandleA, GetProcAddress},
    UI::Input::KeyboardAndMouse::ReleaseCapture,
    UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW, HWND_NOTOPMOST, HWND_TOPMOST, IsWindowVisible,
        SW_HIDE, SW_RESTORE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
        SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, ShowWindow, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOPMOST,
        WS_THICKFRAME, WS_EX_TOOLWINDOW, WS_EX_APPWINDOW, GetCursorPos, HTCAPTION, PostMessageW, WM_NCLBUTTONDOWN,
    },
};

/// Auto-reset keeps a wake request pending during startup. The listener owns
/// the session-local event until process exit and sleeps in the kernel.
pub(crate) fn single_instance() -> std::io::Result<Option<UnboundedReceiver<()>>> {
    instance_event(concat!("Local\\QuotaDeck.GPUI.", env!("CARGO_PKG_VERSION")))
}

fn instance_event(key: &str) -> std::io::Result<Option<UnboundedReceiver<()>>> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, WAIT_OBJECT_0},
        System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject},
    };

    let name: Vec<u16> = key.encode_utf16().chain([0]).collect();
    let (raw, error) = unsafe {
        let raw = CreateEventW(std::ptr::null(), 0, 0, name.as_ptr());
        (raw, GetLastError())
    };
    if raw.is_null() {
        return Err(std::io::Error::from_raw_os_error(error as i32));
    }
    // SAFETY: CreateEventW returned a new non-null handle owned by this process.
    let event = unsafe { OwnedHandle::from_raw_handle(raw) };
    if error == ERROR_ALREADY_EXISTS {
        if unsafe { SetEvent(event.as_raw_handle()) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        return Ok(None);
    }
    let (tx, rx) = mpsc::unbounded_channel();
    std::thread::Builder::new().name("widget-wake".into()).spawn(move || {
        while unsafe { WaitForSingleObject(event.as_raw_handle(), INFINITE) } == WAIT_OBJECT_0 {
            if tx.send(()).is_err() { break; }
        }
    })?;
    Ok(Some(rx))
}

pub(crate) enum TrayAction {
    Open,
    Refresh,
    Quit,
    Command(String),
}

pub(crate) fn update_tray_menu(tray: &TrayIcon, prefs: &Preferences) {
    let menu = Menu::new();
    let refresh = MenuItem::with_id("qd.refresh", "立即刷新", true, None);
    let interval = Submenu::new("刷新间隔", true);
    for minutes in [1, 5, 10, 30] {
        let _ = interval.append(&CheckMenuItem::with_id(format!("qd.interval.{minutes}"), format!("{minutes} 分钟"), true, prefs.refresh_minutes == minutes, None));
    }
    let providers = Submenu::new("显示供应商", true);
    for (id, title) in [("codex", "OpenAI Codex"), ("glm", "GLM Coding Plan")] {
        let shown = !prefs.hidden.contains(id);
        let other = if id == "codex" { "glm" } else { "codex" };
        let _ = providers.append(&CheckMenuItem::with_id(format!("qd.provider.{id}"), title,
            !shown || !prefs.hidden.contains(other), shown, None));
    }
    let charts = Submenu::new("余额趋势图", true);
    let rates = Submenu::new("消耗速率图", true);
    for (key, label, height) in [("off", "关闭", None), ("low", "低", Some(ChartHeight::Low)),
        ("medium", "中", Some(ChartHeight::Medium)), ("high", "高", Some(ChartHeight::High))] {
        let _ = charts.append(&CheckMenuItem::with_id(format!("qd.balance.{key}"), label, true,
            height.map_or(!prefs.chart, |v| prefs.chart && prefs.balance_height == v), None));
        let _ = rates.append(&CheckMenuItem::with_id(format!("qd.rate.{key}"), label, true,
            height.map_or(!prefs.rate_chart, |v| prefs.rate_chart && prefs.rate_height == v), None));
    }
    let _ = charts.append(&PredefinedMenuItem::separator());
    let _ = charts.append(&CheckMenuItem::with_id("qd.forecast", "显示余额预测线", true, prefs.show_balance_forecast, None));
    let _ = charts.append(&CheckMenuItem::with_id("qd.backfill", "回溯到 100%", true, prefs.balance_backfill, None));
    let _ = rates.append(&PredefinedMenuItem::separator());
    let _ = rates.append(&CheckMenuItem::with_id("qd.guide", "显示推荐速率线", true, prefs.show_recommended, None));
    let _ = rates.append(&CheckMenuItem::with_id("qd.log", "对数坐标", true, prefs.rate_log_scale, None));
    let daily = Submenu::new("每日消耗量", true);
    for (key, label, mode) in [("off", "关闭", DailyUsageMode::Off), ("percent", "开启（%）", DailyUsageMode::Percent), ("rate", "开启（% / h）", DailyUsageMode::Rate)] {
        let _ = daily.append(&CheckMenuItem::with_id(format!("qd.daily.{key}"), label, true, prefs.daily_usage_mode == mode, None));
    }
    let _ = rates.append(&daily);
    let codex = Submenu::new("Codex", true);
    let _ = codex.append(&CheckMenuItem::with_id("qd.week", "整周视图", true, prefs.weekly_view == Zoom::Week, None));
    let _ = codex.append(&CheckMenuItem::with_id("qd.until-expiry", "重置前视图", true, prefs.weekly_view == Zoom::UntilExpiry, None));
    let _ = codex.append(&PredefinedMenuItem::separator());
    let _ = codex.append(&CheckMenuItem::with_id("qd.dates", "按天显示", true, prefs.codex_daily, None));
    let _ = codex.append(&MenuItem::with_id("qd.report", "上周用量与导出…", true, None));
    let window = Submenu::new("窗口", true);
    let _ = window.append(&CheckMenuItem::with_id("qd.pin", "始终置顶", true, prefs.topmost, None));
    let _ = window.append(&CheckMenuItem::with_id("qd.lock", "锁定位置和大小", true, prefs.locked, None));
    let _ = window.append(&CheckMenuItem::with_id("qd.footer", "状态栏悬浮显示", true, prefs.footer_floating, None));
    let _ = menu.append_items(&[&MenuItem::with_id("qd.show", "显示面板", true, None), &refresh, &interval,
        &PredefinedMenuItem::separator(), &providers,
        &codex,
        &charts, &rates, &window, &PredefinedMenuItem::separator(),
        &MenuItem::with_id("qd.settings", "设置…", true, None), &MenuItem::with_id("qd.quit", "退出", true, None)]);
    tray.set_menu(Some(Box::new(menu)));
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
            other if other.starts_with("qd.") => TrayAction::Command(other.to_owned()),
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
pub(crate) fn begin_window_drag(window: &Window) -> bool {
    let Some(h) = hwnd(window) else { return false };
    unsafe {
        let mut point = POINT { x: 0, y: 0 };
        if GetCursorPos(&mut point) == 0 { return false; }
        let packed = ((point.x as u16 as u32) | ((point.y as u16 as u32) << 16)) as isize;
        ReleaseCapture();
        PostMessageW(h, WM_NCLBUTTONDOWN, HTCAPTION as usize, packed) != 0
    }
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
        // GPUI already gives this window a premultiplied DirectComposition
        // surface. Suppress separate native background effects, not its alpha.
        if GetWindowLongPtrW(h, GWL_EXSTYLE) as u32 & WS_EX_NOREDIRECTIONBITMAP != 0 {
            // DirectComposition supplies the transparent widget surface. DWM's
            // non-client frame would otherwise add a rectangular desktop shell.
            let policy = DWMNCRP_DISABLED;
            let _ = DwmSetWindowAttribute(
                h, DWMWA_NCRENDERING_POLICY as u32, (&policy as *const i32).cast(),
                std::mem::size_of_val(&policy) as u32,
            );
            disable_legacy_widget_accent(h);
            const DWMSBT_NONE: u32 = 1;
            let _ = DwmSetWindowAttribute(
                h,
                DWMWA_SYSTEMBACKDROP_TYPE as u32,
                (&DWMSBT_NONE as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            );
        }
    }
}

pub(crate) fn sync_widget(window: &Window, pinned: bool) {
    if is_topmost(window) != pinned {
        let _ = topmost(window, pinned);
    }
    let Some(h) = hwnd(window) else { return };
    unsafe {
        let style = GetWindowLongPtrW(h, GWL_EXSTYLE);
        let desired = (style | WS_EX_TOOLWINDOW as isize) & !(WS_EX_APPWINDOW as isize);
        if desired == style { return; }
        SetWindowLongPtrW(h, GWL_EXSTYLE, desired);
        SetWindowPos(h, std::ptr::null_mut(), 0, 0, 0, 0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

// Match the Windows composition attribute ABI used by GPUI itself. Resolve
// at run time rather than introducing a static dependency on this export.
fn disable_legacy_widget_accent(h: HWND) {
    #[repr(C)]
    struct CompositionData {
        attribute: u32,
        data: *mut std::ffi::c_void,
        size: usize,
    }
    type SetCompositionAttribute = unsafe extern "system" fn(HWND, *mut CompositionData) -> i32;
    const WCA_ACCENT_POLICY: u32 = 19;
    unsafe {
        let module = GetModuleHandleA(c"user32.dll".as_ptr().cast());
        if module.is_null() {
            return;
        }
        let Some(proc) = GetProcAddress(module, c"SetWindowCompositionAttribute".as_ptr().cast()) else {
            return;
        };
        let set: SetCompositionAttribute = std::mem::transmute(proc);
        // ACCENT_DISABLED, no flags, tint or animation.
        let mut policy = [0u32; 4];
        let mut attr = CompositionData {
            attribute: WCA_ACCENT_POLICY,
            data: policy.as_mut_ptr().cast(),
            size: std::mem::size_of_val(&policy),
        };
        let _ = set(h, &mut attr);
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
pub(crate) fn restore_widget(window: &Window, pinned: bool) -> bool {
    sync_widget(window, pinned);
    let visible = restore(window);
    sync_widget(window, pinned);
    visible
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

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ChartHeight { Low, Medium, High }

impl ChartHeight {
    pub(crate) fn pixels(self) -> f32 {
        match self { Self::Low => 28., Self::Medium => 52., Self::High => 84. }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Preferences {
    pub(crate) weighted: quota_deck_forecast::WeightedOptions,
    pub(crate) smooth_minutes: u16,
    pub(crate) settings_page: usize,
    pub(crate) daily_usage_mode: crate::rate_model::DailyUsageMode,
    pub(crate) topmost: bool,
    pub(crate) locked: bool,
    pub(crate) light: bool,
    pub(crate) follow_system: bool,
    pub(crate) font_size: u16,
    pub(crate) chart: bool,
    pub(crate) show_balance_forecast: bool,
    pub(crate) balance_backfill: bool,
    pub(crate) card_opacity: CardOpacity,
    pub(crate) codex_daily: bool,
    pub(crate) weekly_view: Zoom,
    pub(crate) early_resets: std::collections::BTreeMap<String, crate::early_reset::Announcement>,
    pub(crate) rate_chart: bool,
    pub(crate) show_recommended: bool,
    pub(crate) rate_log_scale: bool,
    pub(crate) footer_floating: bool,
    pub(crate) balance_height: ChartHeight,
    pub(crate) rate_height: ChartHeight,
    pub(crate) refresh_minutes: u64,
    pub(crate) order: Vec<String>,
    pub(crate) collapsed: BTreeSet<String>,
    pub(crate) hidden: BTreeSet<String>,
    pub(crate) expanded_details: BTreeSet<String>,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            weighted: Default::default(),
            smooth_minutes: quota_model::rate::DEFAULT_SMOOTH_MINUTES,
            settings_page: 0,
            topmost: true,
            daily_usage_mode: crate::rate_model::DailyUsageMode::Off,
            locked: false,
            light: false,
            follow_system: false,
            font_size: 15,
            chart: true,
            show_balance_forecast: true,
            balance_backfill: true,
            card_opacity: CardOpacity::default(),
            codex_daily: true,
            weekly_view: Zoom::Week,
            early_resets: Default::default(),
            rate_chart: true,
            show_recommended: true,
            rate_log_scale: false,
            footer_floating: true,
            balance_height: ChartHeight::Medium,
            rate_height: ChartHeight::Medium,
            refresh_minutes: 5,
            order: Vec::new(),
            collapsed: BTreeSet::new(),
            hidden: BTreeSet::new(),
            expanded_details: BTreeSet::new(),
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
        let mut preferences: Self = (|| {
            let file = std::fs::File::open(preferences_file()?).ok()?;
            let mut bytes = Vec::new();
            file.take(65537).read_to_end(&mut bytes).ok()?;
            if bytes.len() > 65536 {
                return None;
            }
            serde_json::from_slice(&bytes).ok()
        })()
        .unwrap_or_default();
        preferences.normalize_display();
        if ![1, 5, 10, 30].contains(&preferences.refresh_minutes) {
            preferences.refresh_minutes = 5;
        }
        let mut seen = BTreeSet::new();
        preferences.order.retain(|id| !id.is_empty() && id.len() <= 128 && seen.insert(id.clone()));
        preferences.order.truncate(100);
        preferences
    }
    fn normalize_display(&mut self) {
        self.font_size = self.font_size.clamp(10, 28);
        self.weighted.gap_factor = (self.weighted.gap_factor.clamp(1., 5.) * 10.).round() / 10.;
        self.weighted.rate_radius = self.weighted.rate_radius.clamp(1, 180);
        self.weighted.forecast_hours = self.weighted.forecast_hours.map(|v| v.clamp(1, 168));
    }

    pub(crate) fn fresh_for_ms(&self) -> u64 {
        (self.refresh_minutes as f64 * 60_000. * self.weighted.gap_factor).round() as u64
    }

    pub(crate) fn save(&self) -> std::io::Result<()> {
        let file = preferences_file().ok_or(std::io::ErrorKind::InvalidInput)?;
        let dir = file.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
        std::fs::create_dir_all(dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(temp.as_file_mut(), self)?;
        temp.as_file_mut().flush()?;
        temp.persist(file).map_err(|e| e.error)?;
        Ok(())
    }
}

pub(crate) fn toggle(set: &mut BTreeSet<String>, id: &str) {
    if !set.remove(id) {
        set.insert(id.to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_launch_wakes_existing_session_before_ui_is_ready() {
        let key = format!("Local\\QuotaDeck.GPUI.Test.{}", std::process::id());
        let mut rx = instance_event(&key).unwrap().unwrap();
        assert!(instance_event(&key).unwrap().is_none());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while rx.try_recv().is_err() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        drop(rx);
        assert!(instance_event(&key).unwrap().is_none());
    }

    #[test]
    fn display_defaults_and_tuning_bounds() {
        let mut prefs: Preferences = serde_json::from_str(r#"{"light":true}"#).unwrap();
        assert!(prefs.light && !prefs.follow_system);
        assert_eq!(prefs.font_size, 15);
        assert_eq!(prefs.fresh_for_ms(), 450_000);
        assert_eq!(prefs.weighted.forecast_hours, None);
        prefs.follow_system = true;
        prefs.font_size = 44;
        prefs.weighted.rate_radius = 0;
        prefs.weighted.gap_factor = 2.3;
        prefs.weighted.forecast_hours = Some(200);
        let mut saved: Preferences = serde_json::from_value(serde_json::to_value(prefs).unwrap()).unwrap();
        saved.normalize_display();
        assert!(saved.follow_system);
        assert_eq!(saved.font_size, 28);
        assert_eq!(saved.weighted.rate_radius, 1);
        assert_eq!(saved.fresh_for_ms(), 690_000);
        assert_eq!(saved.weighted.forecast_hours, Some(168));
    }

    #[test]
    fn legacy_preferences_preserve_defaults_and_round_trip_independent_card_state() {
        let mut prefs: Preferences = serde_json::from_str(r#"{"locked":true}"#).unwrap();
        assert!(prefs.locked && prefs.codex_daily);
        assert_eq!(prefs.weekly_view, Zoom::Week);
        prefs.weekly_view = Zoom::UntilExpiry;
        assert!(prefs.collapsed.is_empty() && prefs.hidden.is_empty() && prefs.expanded_details.is_empty());
        toggle(&mut prefs.collapsed, "codex");
        toggle(&mut prefs.collapsed, "glm");
        toggle(&mut prefs.collapsed, "codex");
        toggle(&mut prefs.hidden, "custom-1");
        toggle(&mut prefs.expanded_details, "custom-2");
        let saved = serde_json::to_string(&prefs).unwrap();
        let restored: Preferences = serde_json::from_str(&saved).unwrap();
        assert_eq!(restored.weekly_view, Zoom::UntilExpiry);
        assert!(!restored.collapsed.contains("codex") && restored.collapsed.contains("glm"));
        assert!(restored.hidden.contains("custom-1") && restored.expanded_details.contains("custom-2"));
        assert!(!restored.hidden.contains("custom-2") && !restored.expanded_details.contains("custom-1"));
    }
}
