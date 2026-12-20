mod settings;
mod weekly_report;
mod pointer_tip;
use pointer_tip::PointerHint;
mod analysis;
use quota_app::{Analysis, Dataset, Options, refresh::Supplier, supplier::Suppliers};
use crate::{
    chart_parity,
    chart_view,
    credit_view::{CreditView, Zoom},
    forecast::{self, Mode, ModeLabel},
    history_model::Span,
    interaction_model::WindowGesture,
    model::{self, Meter},
    rate_model::{self, DailyUsageMode},
    status_model, widget_layout,
    windows_shell::{self, CardOpacity, ChartHeight, TrayAction},
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::{Icon, menu::{ContextMenuExt, PopupMenuItem}, theme::{Theme, ThemeMode}};
use gpui_kit::component::input::InputState;
use quota_deck_core::extra_service::ExtraService;
use serde_json::Value;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    io::{Read, Write},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

actions!(quota_deck, [LockWidget]);

#[derive(Clone)]
enum QuickAction {
    Refresh, Interval(u64), Provider(String), Balance, Backfill, RateGuide, RateLog, Footer, DailyUsage(DailyUsageMode), LastWeek, WeeklyView(Zoom), Predict(Mode),
    BalanceSize(Option<ChartHeight>), RateSize(Option<ChartHeight>), Dates, Settings, Pin, Lock, Hide, Quit,

}

const LOCK_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="5" y="11" width="14" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4M12 15v2"/></svg>"#;
const UNLOCK_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="5" y="11" width="14" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 7.9-1M12 15v2"/></svg>"#;
const REFRESH_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6v4h-4M4 18v-4h4M4.9 9a7.5 7.5 0 0 1 12.4-2.2L20 10M4 14l2.7 3.2A7.5 7.5 0 0 0 19.1 15"/></svg>"#;
const CREDIT_MARKER_ICON: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 12"><path fill="#f5f6f7" stroke="#15191f" stroke-width="2" stroke-linejoin="round" d="M6 1.8 10.2 6 6 10.2 1.8 6Z"/></svg>"##;
const SETTINGS_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8Z"/><path d="M19.4 13.5a7.8 7.8 0 0 0 0-3l2-1.5-2-3.5-2.4 1a8 8 0 0 0-2.6-1.5L14 2.5h-4L9.6 5A8 8 0 0 0 7 6.5l-2.4-1-2 3.5 2 1.5a7.8 7.8 0 0 0 0 3l-2 1.5 2 3.5 2.4-1a8 8 0 0 0 2.6 1.5l.4 2.5h4l.4-2.5a8 8 0 0 0 2.6-1.5l2.4 1 2-3.5Z"/></svg>"#;

fn menu_item(deck: Entity<Deck>, action: QuickAction, label: String, checked: bool, enabled: bool) -> PopupMenuItem {
    PopupMenuItem::new(label).checked(checked).disabled(!enabled).on_click(move |_, window, cx| {
        deck.update(cx, |deck, cx| deck.apply_quick_action(action.clone(), window, cx));
    })
}

fn apply_theme(light: bool, cx: &mut App) {
    Theme::change(if light { ThemeMode::Light } else { ThemeMode::Dark }, None, cx);
    Theme::update(cx, |theme| {
        theme.colors.popover = rgb(if light { 0xf5f5f5 } else { 0x202124 }).into();
    });
}

#[derive(PartialEq)]
struct ChartHover {
    id: String,
    measured: Option<String>,
    tooltip: String,
    pointer: Point<Pixels>,
}

fn credit_balance_label(f: chart_parity::BalanceForecast, span: Span, label: &str) -> String {
    if f.depleted {
        chart_parity::balance_forecast_label(f, span.start, span.end).unwrap_or_default()
    } else {
        let prefix = if f.preliminary { "初估" } else { "预计" };
        format!("{prefix}{label}时剩 {:.1}%", f.to.1 * 100.)
    }
}

fn chart_id(kind: &str, meter: &Meter, previous: bool) -> String {
    format!("{kind}-plot-{}-{}", meter.id.as_deref().unwrap_or("window"),
        if previous { "previous" } else { "current" })
}

struct Deck {
    focus: FocusHandle,
    snapshot: Arc<Value>,
    display_owner: Option<quota_deck_core::providers::Scope>,
    display_scope: Option<String>,
    mode: Mode,
    analysis_revision: u64,
    supplier_revision: u64,
    dataset: Arc<Dataset>,
    analysis: HashMap<String, Vec<Analysis>>,
    runtime: Option<tokio::runtime::Runtime>,
    shell: windows_shell::Preferences,
    tray: Option<tray_icon::TrayIcon>,
    extras: Arc<ExtraService>,
    suppliers: Vec<Supplier>,
    extra_history: Suppliers,
    collector: Arc<quota_app::collector::Collector>,
    busy: bool,
    refresh_queued: bool,
    gesture: WindowGesture,
    reorder_preview: Option<Vec<String>>,
    reorder_dragged: Option<String>,
    reorder_bounds: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    reorder_offsets: HashMap<String, f32>,
    reorder_revision: u64,
    reorder_start: Option<Point<Pixels>>,
    reorder_pointer: Option<Point<Pixels>>,
    reorder_origin: Option<Bounds<Pixels>>,
    reorder_active: bool,
    reorder_container: Rc<Cell<Option<Bounds<Pixels>>>>,
    reorder_landing: Option<(String, f32)>,
    chart_hover: Option<ChartHover>,
    rate_axes: RefCell<HashMap<String, (u64, f64)>>,
    next_refresh_at: Option<u64>,
    auto_fit_pending: bool,
    layout_fit: Rc<Cell<widget_layout::Fit>>,
    light: bool,
    chart: bool,
    show_balance_forecast: bool,
    settings_window: Option<WindowHandle<settings::SettingsPanel>>,
    settings_pending: bool,
    smoke: bool,
    fixture: bool,
    issue: Option<&'static str>,
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn profile() -> Result<PathBuf, &'static str> {
    profile_path(
        std::env::var_os("QUOTA_DECK_USER_DATA_DIR").map(PathBuf::from),
        dirs::data_local_dir,
    )
}

// The collector lock, read-only feed and samples must resolve to the same
// profile as the Windows Tauri host. Keep UI preferences separate.
fn profile_path(
    custom: Option<PathBuf>,
    local: impl FnOnce() -> Option<PathBuf>,
) -> Result<PathBuf, &'static str> {
    custom
        .or_else(|| local().map(|p| p.join("io.github.moyf.quota-deck-rust").join("profile")))
        .filter(|p| p.is_absolute())
        .ok_or("额度数据目录必须为绝对路径")
}

#[cfg(test)]
mod profile_tests {
    use super::profile_path;
    use std::path::PathBuf;

    #[test]
    fn shares_tauri_profile_and_respects_explicit_overrides() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri-desktop/tauri.conf.json")).unwrap();
        let root = PathBuf::from(r"C:\fixture\Local");
        let expected = root.join(conf["identifier"].as_str().unwrap()).join("profile");
        assert_eq!(profile_path(None, || Some(root)).unwrap(), expected);
        let custom = PathBuf::from(r"D:\fixture\shared");
        assert_eq!(profile_path(Some(custom.clone()), || None).unwrap(), custom);
        assert!(profile_path(Some("relative".into()), || Some(expected)).is_err());
    }
}
fn settings_path() -> Option<PathBuf> {
    let root = PathBuf::from(std::env::var_os("APPDATA")?);
    root.is_absolute().then(|| {
        root.join("quota-deck-gpui")
            .join("forecast-preferences.json")
    })
}

fn read_mode(file: &Path) -> Option<Mode> {
    let mut bytes = Vec::new();
    std::fs::File::open(file)
        .ok()?
        .take(65_537)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > 65_536 {
        return None;
    }
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    serde_json::from_value(value["rateForecastMode"].clone())
        .or_else(|_| serde_json::from_value(value["preferences"]["rateForecastMode"].clone()))
        .ok()
        .or_else(|| (value["preferences"]["showRecommended"] == false).then_some(Mode::Off))
}

fn save_mode(file: &Path, mode: Mode) -> std::io::Result<()> {
    let dir = file.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(dir)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(
        temp.as_file_mut(),
        &serde_json::json!({"rateForecastMode":mode}),
    )?;
    temp.as_file_mut().flush()?;
    temp.persist(file).map_err(|e| e.error)?;
    Ok(())
}

impl Deck {
    fn early_reset(&self, at: u64) -> Option<&crate::early_reset::Announcement> {
        self.display_scope.as_ref().and_then(|key| self.shell.early_resets.get(key))
            .filter(|entry| entry.active(at))
    }

    fn change_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if self.mode == mode { return; }
        self.mode = mode;
        self.rebuild_analysis(cx);
        if !self.fixture && !self.smoke {
            if let Some(path) = settings_path() {
                if save_mode(&path, mode).is_err() {
                    self.issue = Some("预测设置未能保存，本次运行仍可使用");
                }
            }
        }
        cx.notify();
    }


fn history_boundaries(span: Option<Span>, now: u64) -> Vec<f32> {
    span.filter(|span| span.previous).map(|span|
        chart_parity::day_segments(span.end, span.duration(), now).into_iter().map(|day| day.start).collect()
    ).unwrap_or_default()
}

    fn preview_reorder(&mut self, dragged: &str, mouse_y: Pixels) -> bool {
        let bounds = self.reorder_bounds.borrow();
        let mut order = self.reorder_preview.clone().unwrap_or_else(|| {
            let mut visible: Vec<_> = bounds.iter().map(|(id, rect)| (id.clone(), rect.top())).collect();
            visible.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
            visible.into_iter().map(|(id, _)| id).collect()
        });
        let previous = order.clone();
        let Some(from) = order.iter().position(|id| id == dragged) else { return false };
        order.remove(from);
        let destination = order.iter().filter(|id| bounds.get(*id)
            .is_some_and(|rect| mouse_y > rect.top() + rect.size.height * 0.5)).count();
        order.insert(destination, dragged.to_owned());
        self.reorder_dragged = Some(dragged.to_owned());
        if order == previous { self.reorder_preview = Some(order); return false; }
        let Some(top) = previous.iter().filter_map(|id| bounds.get(id).map(|rect| rect.top().as_f32()))
            .min_by(|a, b| a.total_cmp(b)) else { return false };
        let mut next_top = top;
        let mut offsets = HashMap::new();
        for id in &order {
            if let Some(rect) = bounds.get(id) {
                offsets.insert(id.clone(), rect.top().as_f32() - next_top);
                next_top += rect.size.height.as_f32() + 14.;
            }
        }
        drop(bounds);
        self.reorder_offsets = offsets;
        self.reorder_revision = self.reorder_revision.wrapping_add(1);
        self.reorder_preview = Some(order);
        true
    }
    fn refresh_delay(&self) -> u64 {
        if let Some(at) = self.snapshot["takeoverAt"].as_u64() { at.saturating_sub(now()).min(3_600_000) }
        else if self.snapshot["observer"] == true { quota_app::refresh::FOLLOW_MS }
        else { self.shell.refresh_minutes * 60_000 }
    }

    fn set_refresh_interval(&mut self, minutes: u64) {
        if ![1, 5, 10, 30].contains(&minutes) { return; }
        self.shell.refresh_minutes = minutes;
        if !self.busy && self.snapshot["observer"] != true { self.next_refresh_at = Some(now().saturating_add(self.refresh_delay())); }
    }
    fn refresh(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.request_refresh(cx);
    }
    fn save_shell(&mut self) {
        if self.fixture { return; }
        if !self.shell.follow_system { self.shell.light = self.light; }
        self.shell.chart = self.chart;
        self.shell.show_balance_forecast = self.show_balance_forecast;
        if let Some(tray) = &self.tray { windows_shell::update_tray_menu(tray, &self.shell); }
        if self.shell.save().is_err() {
            self.issue = Some("窗口设置未能保存");
        }
    }
    fn update_tray_tooltip(&self) {
        let Some(tray) = &self.tray else { return };
        let summarize = |id: &str, label: &str| {
            let provider = &self.snapshot["providers"][id];
            if provider.is_null() { return format!("{label} …"); }
            if provider["error"].is_string() && provider["data"].is_null() { return format!("{label} 离线"); }
            let data = &provider["data"];
            let window = if id == "glm" { &data["tokenWindow"] } else { &data["windows"][0] };
            let used = window["usedPercent"].as_f64().map(|v| format!("{v:.0}%")).unwrap_or_else(|| "—".into());
            let reset = window["resetAt"].as_u64().map(|t| format!("，{}", status_model::reset_countdown(t, now()))).unwrap_or_default();
            let stale = if provider["error"].is_string() { "（沿用旧数据）" } else { "" };
            format!("{label} {used}{reset}{stale}")
        };
        let summary = format!("Quota Deck · {} · {}", summarize("glm", "GLM"), summarize("codex", "Codex"));
        let summary = if let Some(at) = self.snapshot["takeoverAt"].as_u64() {
            format!("已接管 · {} · {summary}", status_model::refresh_countdown(at, now()))
        } else if self.snapshot["observer"] == true { format!("只读跟随 · {summary}") } else { summary };
        let _ = tray.set_tooltip(Some(summary));
    }
    fn dismiss_chart_hover(&mut self, cx: &mut Context<Self>) {
        if self.chart_hover.take().is_some() {
            cx.notify();
        }
    }

    fn start_shell(&mut self, window: &mut Window, cx: &mut Context<Self>,
        wake: Option<tokio::sync::mpsc::UnboundedReceiver<()>>) {
        if let Some(mut wake) = wake {
            cx.spawn_in(window, async move |this, cx| {
                while wake.recv().await.is_some() {
                    if this.update_in(cx, |deck, window, _| {
                        windows_shell::restore_widget(window, deck.shell.topmost);
                    }).is_err() { break; }
                }
            }).detach();
        }
        cx.observe_window_appearance(window, |deck, window, cx| {
            if deck.shell.follow_system {
                deck.light = ThemeMode::from(window.appearance()) == ThemeMode::Light;
                apply_theme(deck.light, cx);
                cx.refresh_windows();
                cx.notify();
            }
        }).detach();
        cx.observe_window_visibility(window, |deck, _, window, _| {
            windows_shell::sync_widget(window, deck.shell.topmost);
        }).detach();
        cx.observe_window_display(window, |deck, window, _| {
            windows_shell::sync_widget(window, deck.shell.topmost);
        }).detach();
        cx.observe_window_activation(window, |deck, window, cx| {
            windows_shell::sync_widget(window, deck.shell.topmost);
            if !window.is_window_active() {
                deck.dismiss_chart_hover(cx);
            }
        }).detach();
        windows_shell::sync_widget(window, self.shell.topmost);
        if self.shell.locked {
            let _ = windows_shell::set_resizable(window, false);
        }
        windows_shell::hide_frame_border(window);
        // Set the tool-window style before Explorer first sees the widget.
        window.activate_window();
        match windows_shell::create_tray() {
            Ok((tray, mut events)) => {
                self.tray = Some(tray);
                if let Some(tray) = &self.tray { windows_shell::update_tray_menu(tray, &self.shell); }
                self.update_tray_tooltip();
                window.on_window_should_close(cx, |window, _| !windows_shell::hide(window));
                cx.spawn_in(window, async move |this, cx| {
                    while let Some(action) = events.recv().await {
                        if this
                            .update_in(cx, |deck, window, cx| match action {
                                TrayAction::Open => {
                                    let _ = windows_shell::restore_widget(window, deck.shell.topmost);
                                }
                                TrayAction::Refresh => {
                                    deck.request_refresh(cx);
                                }
                                TrayAction::Quit => cx.quit(),
                                TrayAction::Command(command) => {
                                    let height = |v| match v { "off" => Some(None), "low" => Some(Some(ChartHeight::Low)), "medium" => Some(Some(ChartHeight::Medium)), "high" => Some(Some(ChartHeight::High)), _ => None };
                                    let action = match command.as_str() {
                                        "qd.settings" => Some(QuickAction::Settings),
                                        "qd.forecast" => Some(QuickAction::Balance),
                                        "qd.backfill" => Some(QuickAction::Backfill),
                                        "qd.guide" => Some(QuickAction::RateGuide),
                                        "qd.log" => Some(QuickAction::RateLog),
                                        "qd.pin" => Some(QuickAction::Pin),
                                        "qd.lock" => Some(QuickAction::Lock),
                                        "qd.footer" => Some(QuickAction::Footer),
                                        "qd.dates" => Some(QuickAction::Dates),
                                        "qd.week" => Some(QuickAction::WeeklyView(Zoom::Week)),
                                        "qd.until-expiry" => Some(QuickAction::WeeklyView(Zoom::UntilExpiry)),
                                        "qd.report" => Some(QuickAction::LastWeek),
                                        "qd.daily.off" => Some(QuickAction::DailyUsage(DailyUsageMode::Off)),
                                        "qd.daily.percent" => Some(QuickAction::DailyUsage(DailyUsageMode::Percent)),
                                        "qd.daily.rate" => Some(QuickAction::DailyUsage(DailyUsageMode::Rate)),
                                        s if s.starts_with("qd.interval.") => s[12..].parse().ok().map(QuickAction::Interval),
                                        s if s.starts_with("qd.provider.") => Some(QuickAction::Provider(s[12..].to_owned())),
                                        s if s.starts_with("qd.balance.") => height(&s[11..]).map(QuickAction::BalanceSize),
                                        s if s.starts_with("qd.rate.") => height(&s[8..]).map(QuickAction::RateSize),
                                        _ => None,
                                    };
                                    if let Some(action) = action { deck.apply_quick_action(action, window, cx); }
                                }
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                })
                .detach();
            }
            Err(err) => {
                self.issue = Some(err);
                window.on_window_should_close(cx, |_, app| {
                    app.quit();
                    true
                });
            }
        }
        if !self.smoke && !self.fixture {
            let executor = cx.background_executor().clone();
            cx.spawn(async move |this, cx| {
                loop {
                    let delay = match this
                        .update(cx, |deck, cx| {
                            if deck.next_refresh_at.is_some_and(|next| now() >= next) {
                                deck.refresh_with_intent(true, cx);
                            } else {
                                cx.notify();
                            }
                            deck.next_refresh_at.map_or(30_000, |next| next.saturating_sub(now()).clamp(1, 30_000))
                        })
                    { Ok(delay) => delay, Err(_) => break };
                    executor.timer(Duration::from_millis(delay)).await;
                }
            })
            .detach();
        }
    }
    fn ink(&self) -> Rgba {
        if self.light {
            rgb(0x151d2c)
        } else {
            rgb(0xf4f4f5)
        }
    }
    fn panel(&self) -> Rgba {
        self.surface(self.shell.card_opacity.alpha())
    }
    fn footer_fill(&self) -> Rgba {
        self.surface((u16::from(self.shell.card_opacity.alpha()) * 2 / 3) as u8)
    }
    fn surface(&self, alpha: u8) -> Rgba {
        let base = if self.light { 0xf9fafc00 } else { 0x11121500 };
        rgba(base | u32::from(alpha))
    }
    fn muted(&self) -> Rgba {
        if self.light { rgb(0x354155) } else { rgba(0xf4f4f5bb) }
    }
    fn track(&self) -> Rgba {
        if self.light {
            rgba(0x151d2c24)
        } else {
            rgba(0xffffff21)
        }
    }
    fn green(&self) -> Rgba {
        if self.light {
            rgb(0x08673e)
        } else {
            rgb(0x4ade80)
        }
    }
    fn meter_heading(&self, m: &Meter, dated: bool) -> Div {
        let reset = (!dated).then(|| m.reset_at).flatten().map(|t| {
            let min = t.saturating_sub(now()) / 60_000;
            format!(" · {}h {:02}m 重置", min / 60, min % 60)
        }).unwrap_or_default();
        div()
            .flex()
            .flex_wrap().justify_between()
            .child(format!("{}{reset}", m.label))
            .child(div().text_color(self.codex_tone(m))
                .child(format!("{:.0}%", 100. - m.remaining)))
    }

    fn meter_tone(&self, m: &Meter) -> Rgba {
        self.codex_tone(m)
    }

    fn codex_tone(&self, m: &Meter) -> Rgba {
        if m.remaining <= 10. { rgb(0xff6568) }
        else if m.remaining <= 25. { rgb(0xeab308) }
        else { self.green() }
    }

    fn meter_bar(&self, m: &Meter) -> Div {
        div().h(px(5.)).rounded(px(3.)).bg(self.track()).child(
            div().w(relative(1. - m.remaining as f32 / 100.)).h_full().rounded(px(3.))
                .bg(self.meter_tone(m)),
        )
    }

    fn meter(&self, m: &Meter) -> Div {
        div().flex().flex_col().gap(px(4.))
            .child(self.meter_heading(m, false))
            .child(self.meter_bar(m))
    }

    fn credit_heading(&self, meter: &Meter, cx: &mut Context<Self>) -> Div {
        let mut switches = div().flex().gap(px(2.)).rounded(px(6.))
            .bg(self.track().opacity(0.45)).p(px(2.)).text_size(px(11.));
        for (view, key, label, help) in [
            (Zoom::Week, "week", "整周", "从本周起点到自然重置"),
            (Zoom::UntilExpiry, "expiry", "重置前", "从本周起点到最近的券到期或提前重置"),
        ] {
            let selected = self.shell.weekly_view == view;
            let hover = self.track();
            let id = format!("{}-{key}", meter.id.as_deref().unwrap_or("codex"));
            switches = switches.child(div().id(SharedString::from(id))
                .px(px(6.)).py(px(1.)).rounded(px(4.)).cursor_pointer()
                .role(Role::Button).aria_label(help)
                .text_color(if selected { self.ink() } else { self.muted() })
                .when(selected, |el| el.bg(self.track()))
                .hover(move |s| s.bg(hover))
                .pointer_hint(help, self.light)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |deck, _, window, cx| {
                    cx.stop_propagation();
                    if deck.shell.weekly_view != view {
                        deck.apply_quick_action(QuickAction::WeeklyView(view), window, cx);
                    }
                })).child(label));
        }
        div().flex().items_center().justify_between()
            .child(meter.label.clone()).child(switches)
            .child(div().text_color(self.codex_tone(meter)).child(format!("{:.0}%", 100. - meter.remaining)))
    }

    fn meter_calendar(&self, m: &Meter, days: Vec<chart_parity::DaySegment>, at: u64, expiries: &Value, focus: Option<CreditView>) -> Div {
        let ink = if self.light { rgb(0x142030) } else { rgb(0xe4e9f0) };
        let dim = if self.light { rgb(0x4d5965) } else { rgb(0xaab3bf) };
        let axis = focus.map(|v| v.visible).or_else(|| Span::for_meter(m, false));
        let elapsed = axis.map_or(0., |s| s.x(at.clamp(s.start, s.end)));
        let expected_tint = if self.light { rgba(0x151d2c75) } else { rgba(0xffffff6e) };
        let mut bar = div().relative().h(px(7.)).rounded(px(4.)).overflow_hidden().bg(self.track())
            .child(div().absolute().left(px(0.)).top(px(0.)).h_full()
                .w(relative(1. - m.remaining as f32 / 100.)).rounded(px(4.)).bg(self.codex_tone(m)))
            .child(div().absolute().left(px(0.)).top(px(0.)).h_full().w(relative(elapsed)).bg(expected_tint));
        let has_days = !days.is_empty();
        for (i, day) in days.iter().enumerate() {
            if i > 0 {
                bar = bar.child(div().absolute().left(relative(day.start)).top(px(0.))
                    .w(px(1.)).h_full().bg(self.panel()));
            }
        }
        if axis.is_some_and(|s| (s.start..=s.end).contains(&at)) {
            bar = bar.child(div().absolute().left(relative(elapsed)).ml(px(-2.))
                .top(px(0.)).w(px(4.)).h_full().bg(rgba(0x15191fdd))
                .child(div().ml(px(1.)).w(px(2.)).h_full().bg(rgb(0xf5f6f7))));
        }
        // Measure each date in the actual font and available axis width. Draw
        // today's label first so a short boundary day cannot crowd it out.
        let labels = canvas(move |bounds: Bounds<Pixels>, window: &mut Window, _| {
            let font = window.text_style().font();
            let mut candidates = Vec::new();
            for day in &days {
                let text: SharedString = day.label.clone().into();
                let run = TextRun { len: text.len(), font: font.clone(),
                    color: if day.today { ink.into() } else { dim.into() }, ..Default::default() };
                let line = window.text_system().shape_line(text, px(10.), &[run], None);
                let width = line.width();
                let slot = bounds.size.width * (day.end - day.start);
                if width > bounds.size.width || (!day.today && width + px(2.) > slot) { continue; }
                let start = (bounds.size.width * day.start).min(bounds.size.width - width).max(px(0.));
                candidates.push((day.today, start, width, line));
            }
            let measured: Vec<_> = candidates.iter().map(|(today, start, width, _)|
                (*today, start.as_f32(), width.as_f32())).collect();
            let selected = chart_parity::select_day_labels(&measured);
            candidates.into_iter().enumerate().filter_map(|(index, (_, start, width, line))|
                selected.contains(&index).then_some((start, width, line))).collect::<Vec<_>>()
        }, |bounds: Bounds<Pixels>, labels, window: &mut Window, cx| {
            for (x, _, line) in labels {
                let _ = line.paint(point(bounds.left() + x, bounds.top()), px(14.), TextAlign::Left, None, window, cx);
            }
        }).w_full().h(px(14.));
        let mut bar_row = div().relative().w_full().h(px(11.))
            .child(bar.absolute().left(px(0.)).top(px(2.)).w_full());
        if let Some(view) = focus {
            let expiry = chart_parity::local_reset_label(view.visible.end).unwrap_or_default();
            bar_row = bar_row.child(div().id("focused-credit-expiry").absolute().right(px(-5.)).top(px(0.))
                .pointer_hint(format!("{} · {expiry}", view.label()), self.light)
                .child(Icon::default().data(CREDIT_MARKER_ICON).size(px(11.))));
        } else if let (Some(end), Some(period)) = (m.reset_at, m.period_ms) {
            if let Some(start) = end.checked_sub(period) {
                for (index, (position, time)) in status_model::credit_markers(expiries, at, start, end).into_iter().enumerate() {
                    let label = format!("本周期内有重置券可用：{} 到期", chart_parity::local_reset_label(time).unwrap_or_default());
                    let id = format!("credit-marker-{}-{index}", m.id.as_deref().unwrap_or("window"));
                    bar_row = bar_row.child(div().id(SharedString::from(id)).absolute()
                        .left(relative(position)).ml(px(-5.)).top(px(0.))
                        .pointer_hint(label, self.light)
                        .child(Icon::default().data(CREDIT_MARKER_ICON).size(px(11.))));
                }
            }
        }
        let mut timeline = div().flex().flex_col().gap(px(2.)).child(bar_row);
        if has_days { timeline = timeline.child(labels); }
        if let Some(end) = m.reset_at {
            let countdown = focus.map_or_else(|| status_model::reset_countdown(end, at), |view| view.countdown(at));
            let label = match focus {
                Some(view) => format!("{} {}", view.label(), chart_parity::local_reset_label(view.visible.end).unwrap_or_default()),
                None => chart_parity::local_reset_label(end).unwrap_or_default(),
            };
            timeline = timeline.child(div().flex().justify_between().text_size(px(10.))
                .text_color(dim).child(countdown).child(label));
        }
        timeline
    }

    fn chart(&self, m: &Meter, at: u64, previous: bool, focus: Option<CreditView>, cx: &mut Context<Self>) -> impl IntoElement {
        let span = focus.map(|v| v.visible).or_else(|| Span::for_meter(m, previous));
        let analysis = self.analyzed("codex", m, previous);
        let forecast = analysis.filter(|a| self.show_balance_forecast && at < a.facts.span.end).and_then(|a| a.green)
            .and_then(|f| match focus { Some(v) => v.balance(f), None => Some(f) });
        let dim = if self.light { rgb(0x4d5965) } else { rgb(0xaab3bf) };
        let mut data = analysis.map(|a| model::from_history(&a.facts.history, a.facts.span))
            .unwrap_or(model::BalanceChart {runs:vec![],breaks:vec![]});
        if let Some(v) = focus {
            v.runs(&mut data.runs);
            data.breaks.retain_mut(|gap| {
                if matches!(gap.kind, crate::history_model::BreakKind::Event { .. }) && gap.to.0 > v.week.x(v.visible.end) { return false; }
                let Some((a, b)) = v.segment(gap.from, gap.to) else { return false; };
                gap.from = a;
                gap.to = b;
                true
            });
        }
        let empty = data.runs.is_empty() && forecast.is_none();
        let guide = if self.light { rgba(0x16854caa) } else { rgba(0x43d28aaf) };
        let key = chart_id("balance", m, previous);
        let caption = self.chart_hover.as_ref().filter(|hover| hover.id == key).and_then(|hover| hover.measured.clone()).unwrap_or_else(|| match (focus, forecast) {
            (Some(view), Some(f)) => credit_balance_label(f, span.unwrap(), view.label()),
            _ => "0–100%".into(),
        });
        div().flex().flex_col().gap(px(2.))
            .child(div().flex().justify_between().text_size(px(11.)).text_color(dim)
                .child("余额").child(caption))
            .child(div().relative().child(self.plot_with_hover(key, "balance", m, span, focus, data.runs, data.breaks, forecast,
                self.green(), self.muted().alpha(0.35), guide, 100., "%", self.shell.balance_height.pixels(),
                false, vec![], false, vec![], Vec::new(), None, cx))
                .when(empty, |el| el.child(div().absolute().left(px(4.)).top(px(8.))
                    .text_size(px(10.)).text_color(dim).child(if previous { "上周暂无记录" } else { "暂无连续有效采样" }))))
    }

    fn balance_plot(&self, analysis: &Analysis) -> impl IntoElement {
        let guide = if self.light { rgba(0x16854caa) } else { rgba(0x43d28aaf) };
        let chart = model::from_history(&analysis.facts.history, analysis.facts.span);
        chart_view::balance_plot(Rc::new(chart.runs), chart.breaks, None, self.green(), self.muted().alpha(0.35), guide, px(self.shell.balance_height.pixels()), None, None, true, Vec::new(), false, analysis.facts.backfill, self.shell.balance_backfill, Vec::new(), Vec::new(), 0., None)
    }
    fn plot_with_hover(
        &self, id: String, kind: &'static str, meter: &Meter, span: Option<Span>, focus: Option<CreditView>, series: Vec<Vec<(f32, f32)>>,
        breaks: Vec<model::PlotBreak>, forecast: Option<chart_parity::BalanceForecast>,
        tone: Rgba, axis: Rgba, guide: Rgba, value_scale: f64, unit: &'static str, height: f32, logarithmic: bool,
        daily_bars: Vec<(f32, f32, f32)>, daily_percentage: bool, daily_labels: Vec<(f32, f32, f32, String)>, projected: Vec<(f32, f32)>,
        budget: Option<quota_deck_forecast::Budget>, cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let shared = Rc::new(series);
        let estimated_start = if kind == "balance" && !span.is_some_and(|s| s.previous) {
            self.analyzed("codex", meter, false).and_then(|a| a.facts.backfill)
                .and_then(|p| match focus {
                    Some(v) => Some(v.point(p)),
                    None => Some(p),
                })
        } else { None };
        let now_marker = span.filter(|s| !s.previous).map(|s| (s.start, s.duration())).and_then(|(start, period)| {
            let at = now();
            let (sample_x, sample_y) = *shared.last()?.last()?;
            let sampled_at = start.saturating_add((sample_x as f64 * period as f64) as u64);
            let fresh = at >= sampled_at && at - sampled_at <= self.shell.fresh_for_ms();
            (fresh && at >= start && at <= start.saturating_add(period))
                .then(|| (((at - start) as f64 / period as f64) as f32, sample_y))
        });
        let move_series = shared.clone();
        let bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
        let measured = bounds.clone();
        let move_id = id.clone();
        let exit_id = id.clone();
        let opacity = budget.map_or(0., |b| 0.08 + 0.16 * b.pressure as f32);
        let budget_tip = budget.map(|b| {
            let minutes = b.duration_ms / 60_000;
            let duration = match minutes {
                0 => "<1m".to_string(),
                1..=59 => format!("{minutes}m"),
                _ => format!("{}h{:02}m", minutes / 60, minutes % 60),
            };
            format!("{duration} 用 {:.1}% · 均 {:.2}%/h", b.remaining, b.mean_per_hour)
        });
        let mean = budget.filter(|_| focus.is_some()).map(|b| b.mean_per_hour);
        let echo = chart_parity::MeanEcho::new(mean.map(|m| (m / value_scale) as f32), &projected);
        let log_max = logarithmic.then_some(value_scale);
        let tooltip_projection = projected.clone();
        let tooltip_bars = daily_bars.clone();
        let tip = self.chart_hover.as_ref().filter(|hover| hover.id == id)
            .map(|hover| (hover.pointer, hover.tooltip.clone()));
        let light = self.light;
        div().id(SharedString::from(id)).relative()
            .on_prepaint(move |rect, _, _| measured.set(Some(rect)))
            .on_mouse_move(cx.listener(move |deck, event: &MouseMoveEvent, _, cx| {
                if event.dragging() {
                    deck.dismiss_chart_hover(cx);
                    return;
                }
                let next = bounds.get().and_then(|rect| {
                    let width = rect.size.width.as_f32();
                    let height = rect.size.height.as_f32();
                    if width <= 0. || height <= 0. { return None; }
                    let at_x = (event.position.x - rect.left()).as_f32();
                    let x = at_x / width;
                    let y = (event.position.y - rect.top()).as_f32();
                    if !(0. ..=1.).contains(&x) || !(0. ..=height).contains(&y) { return None; }
                    let measured = chart_parity::nearest_in_runs(&move_series, x, 2. / width)
                        .and_then(|(sample_x, sample_y)| {
                            let span = span?;
                            let time = span.start.saturating_add((sample_x as f64 * span.duration() as f64) as u64);
                            Some(format!("{} · {:.2}{unit}", chart_parity::local_reset_label(time)?, sample_y as f64 * value_scale))
                        });
                    let screen_y = |value| height * chart_parity::plot_y(value, log_max);
                    let echo_tip = mean.filter(|_| echo.is_some_and(|line| line.hit(x, y, height, log_max)))
                        .map(|mean| format!("目标均速回显线 · {mean:.2}%/h\n按当前余额算，供对照历史实测"));
                    let guide_tip = forecast.and_then(|f| {
                        if x < f.from.0 - 4. / width || x > f.to.0 + 4. / width { return None; }
                        let dx = f.to.0 - f.from.0;
                        let fraction = if dx > 0. { ((x - f.from.0) / dx).clamp(0., 1.) } else { 1. };
                        let value = f.from.1 + (f.to.1 - f.from.1) * fraction;
                        if (y - screen_y(value)).abs() > 7. { return None; }
                        if kind == "balance" {
                            let span = span?;
                            let time = span.start + (f64::from(x.clamp(f.from.0, f.to.0)) * span.duration() as f64).round() as u64;
                            let stamp = chart_parity::local_reset_label(time)?;
                            let result = if let Some(view) = focus { credit_balance_label(f, span, view.label()) }
                                else { chart_parity::balance_forecast_label(f, span.start, span.end)? };
                            let minutes = f.lookback_ms / 60_000;
                            let basis = if minutes % 60 == 0 { format!("{}h", minutes / 60) }
                                else { format!("{}h{:02}m", minutes / 60, minutes % 60) };
                            Some(format!("{stamp} · 预计余额 {:.1}%\n{result} · 近{basis}", value * 100.))
                        } else {
                            Some(format!("推荐速率 {:.2} % / 天（均摊）", f.from.1 as f64 * value_scale * 24.))
                        }
                    });
                    let projected_tip = tooltip_projection.windows(2)
                        .find(|p| x >= p[0].0 && x <= p[1].0 && p[1].0 > p[0].0)
                        .and_then(|p| {
                            let span = span?;
                            let t = span.start + (f64::from(x) * span.duration() as f64).round() as u64;
                            let stamp = chart_parity::local_reset_label(t)?;
                            let fraction = (x - p[0].0) / (p[1].0 - p[0].0);
                            let value = p[0].1 + (p[1].1 - p[0].1) * fraction;
                            let rate = value as f64 * value_scale;
                            let text = match &budget_tip {
                                Some(summary) => format!("{stamp} · 建议 {rate:.2}%/h\n{summary}"),
                                None => format!("{stamp} · 预测 {rate:.2}%/h"),
                            };
                            Some((value, text))
                        });
                    let daily_tip = tooltip_bars.iter().enumerate().find_map(|(i, (left, right, top))| {
                        let top = if daily_percentage { height * (0.94 - 0.88 * top) } else { screen_y(*top) };
                        if x >= *left && x <= *right && y >= top && y <= height * 0.94 {
                            return daily_labels.get(i).map(|(_, _, _, label)| label.clone());
                        }
                        None
                    });
                    let in_budget = budget.is_some() && projected_tip.as_ref().is_some_and(|(value, _)| {
                        y >= screen_y(*value) - 7. && y <= height * 0.94
                    });
                    let tooltip = echo_tip.or(guide_tip)
                        .or_else(|| projected_tip.as_ref().filter(|(value, _)| in_budget || (y - screen_y(*value)).abs() <= 7.).map(|(_, tip)| tip.clone()))
                        .or(daily_tip)
                        .or_else(|| measured.clone())
                        .or_else(|| projected_tip.map(|(_, tip)| tip))
                        .unwrap_or_else(|| {
                            if let Some(v) = focus {
                                let t = v.visible.start + (f64::from(x) * v.visible.duration() as f64).round() as u64;
                                if t > now() {
                                    return format!("距{} {} 分钟", v.label(), v.visible.end.saturating_sub(t).div_ceil(60_000));
                                }
                            }
                            "该位置没有连续采样".into()
                        });
                    Some(ChartHover { id: move_id.clone(), measured, tooltip, pointer: event.position })
                });
                if deck.chart_hover != next { deck.chart_hover = next; cx.notify(); }
            }))
            .on_hover(cx.listener(move |deck, hovered: &bool, _, cx| {
                // The next chart may already own the readout when this exit arrives.
                if !*hovered && deck.chart_hover.as_ref().is_some_and(|hover| hover.id == exit_id) {
                    deck.dismiss_chart_hover(cx);
                }
            }))
            .child(chart_view::balance_plot(shared, breaks, forecast, tone, axis, guide, px(height),
                log_max, now_marker, kind == "balance", daily_bars, daily_percentage, estimated_start, self.shell.balance_backfill && !span.is_some_and(|s| s.previous), Self::history_boundaries(span, now()), projected, opacity, echo))
            .when_some(tip, |el, (pointer, text)| {
                el.child(deferred(pointer_tip::bubble(pointer, text, light)))
            })
    }
    fn rate_chart(&self, meter: &Meter, at: u64, supplier: Option<&str>, previous: bool, focus: Option<CreditView>, cx: &mut Context<Self>) -> impl IntoElement {
        let dim = if self.light { rgb(0x4d5965) } else { rgb(0xaab3bf) };
        let blue = if self.light { rgb(0x1564ad) } else { rgb(0x74b5ff) };
        let provider_id = supplier.unwrap_or("codex");
        let span = focus.map(|v| v.visible).or_else(|| Span::for_meter(meter, previous));
        let analysis = self.analyzed(provider_id, meter, previous);
        let mode = if focus.is_none() && analysis.is_some_and(|a| a.facts.capabilities.daily) { self.shell.daily_usage_mode } else { DailyUsageMode::Off };
        let days = analysis.filter(|_| mode != DailyUsageMode::Off)
            .map(|a| a.facts.daily.as_slice()).unwrap_or_default();
        let mut series = analysis.map(|a| {
            let recommendation = a.recommended.filter(|_| self.shell.show_recommended && at < a.facts.span.end);
            let mut series = rate_model::from_rates(&a.rates, a.facts.span, recommendation);
            if mode == DailyUsageMode::Rate { series.include_daily_rates(days); }
            series
        });
        let gold_plot = analysis.and_then(|a| a.gold.as_ref()).filter(|p|
            self.mode != Mode::Off && at < p.credit_target.unwrap_or(p.reset_at));
        let mut projected = match (series.as_mut(), gold_plot) {
            (Some(series), Some(plot)) => series.with_projection(plot),
            _ => Vec::new(),
        };
        if let (Some(v), Some(s)) = (focus, series.as_mut()) {
            v.runs(&mut s.runs);
            v.guide(&mut projected);
        }
        let budget = gold_plot.filter(|p| focus.is_none_or(|v| p.credit_target == Some(v.visible.end)))
            .and_then(|p| p.budget);
        let latest = analysis.and_then(|a| a.rates.last()?.last()).filter(|(t, _)| {
            at >= *t && at - *t <= self.shell.fresh_for_ms() && span.is_some_and(|s| *t >= s.start)
        });
        let key = format!("{provider_id}:{}", chart_id("rate", meter, previous));
        if let (Some(series), Some(axis)) = (series.as_mut(), span) {
            let mut axes = self.rate_axes.borrow_mut();
            let entry = axes.entry(key.clone()).or_insert((axis.end, 0.));
            let prior = (entry.0 == axis.end).then_some(entry.1);
            series.stabilize(&mut projected, prior, focus.is_some());
            *entry = (axis.end, series.max_per_hour);
        }
        let maximum = series.as_ref().map_or(1., |s| s.max_per_hour);
        let percent = mode == DailyUsageMode::Percent;
        let ceiling = if percent { days.iter().fold(100.0_f64, |max, day| max.max(day.used.ceil())) } else { maximum };
        let labels: Vec<_> = days.iter().map(|day| {
            let rate = if percent { String::new() } else { format!(" · {:.2} % / h", day.rate) };
            let value = ((if percent { day.used } else { day.rate }) / ceiling).clamp(0., 1.) as f32;
            (day.start, day.observed_end, value, format!("{} 已记录消耗 {:.2}%{}", day.date, day.used, rate))
        }).collect();
        let bars = labels.iter().map(|(start, end, value, _)| (*start, *end, *value)).collect();
        let (runs, guide) = match series {
            Some(series) => (series.runs, series.recommendation.map(|(x, y)| chart_parity::BalanceForecast {
                from: (x, y), to: (1., y), depleted: false, preliminary: false, lookback_ms: 0, rate_per_hour: y as f64 * maximum,
            })),
            None => (Vec::new(), None),
        };
        let has_echo = focus.is_some() && projected.first().is_some_and(|p| p.0 > 0.);
        let empty = runs.is_empty() && projected.is_empty() && guide.is_none();
        let gold = if self.light { rgba(0x976219e0) } else { rgba(0xe5bd72dc) };
        let reading = self.chart_hover.as_ref().filter(|hover| hover.id == key).and_then(|hover| hover.measured.clone());
        let caption = reading.clone().unwrap_or_else(|| format!("0–{maximum:.0}% / h"));
        div().flex().flex_col().gap(px(2.))
            .child(div().flex().justify_between().text_size(px(11.)).text_color(dim)
                .when_some(focus, |el, _| {
                    // The right-hand reading replaces the live number without wrapping the row.
                    let live = if reading.is_some() { "实测".to_string() }
                        else { latest.map_or_else(|| "实测 —".into(), |(_, rate)| format!("实测 {rate:.1}")) };
                    el.child(div().flex().gap(px(6.)).child(div().text_color(blue).child(live))
                        .when_some(budget, |el, b| el.child(div().text_color(gold)
                            .child(if has_echo && reading.is_some() { format!("均速回显线 {:.1}", b.mean_per_hour) }
                                else if has_echo { format!("目标均速回显线 {:.1}", b.mean_per_hour) }
                                else { format!("目标均速 {:.1}", b.mean_per_hour) }))))
                })
                .when(focus.is_none(), |el| el.child({
                    let label = if percent { "日累计（%）" } else { "消耗" };
                    let credit = gold_plot.is_some_and(|p| p.credit_target.is_some());
                    match budget {
                        Some(b) if b.pressure > 0. || credit => {
                            let target = if credit { "券到期前" } else { "重置前" };
                            format!("{label} · {target}用 {:.1}%", b.remaining)
                        }
                        _ => label.to_string(),
                    }
                }))
                .child(caption))
            .child(div().relative().child(self.plot_with_hover(key, "rate", meter, span, focus, runs, Vec::new(), guide,
                blue, dim.alpha(0.35), gold, maximum, "% / h", self.shell.rate_height.pixels(),
                self.shell.rate_log_scale, bars, percent, labels, projected, budget, cx))
                .when(empty, |el| el.child(div().absolute().left(px(4.)).top(px(8.))
                    .text_size(px(10.)).text_color(dim).child(format!("需连续有效采样满 {} 分钟", self.shell.weighted.rate_radius)))))
    }

    fn card(&self, title: &str) -> Div {
        self.card_frame().child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(title.to_owned()))
    }
    fn card_frame(&self) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(14.))
            .py(px(12.))
            .flex_none()
            .rounded(px(12.))
            .border_1()
            .border_color(self.track())
            .bg(self.panel())
            .shadow_md()
    }
    fn provider_header(
        &self, id: &str, title: &str, provider: &Value, cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let collapsed = self.shell.collapsed.contains(id);
        let data = &provider["data"];
        let used = model::meters(data).map(|m| 100. - m.remaining).next()
            .or_else(|| data["tokenWindow"]["usedPercent"].as_f64());
        let summary = if collapsed {
            used.map(|n| format!("{n:.0}%")).unwrap_or_else(|| {
                if provider["error"].is_string() { "离线".into() } else { "暂无额度".into() }
            })
        } else {
            String::new()
        };
        let summary_color = match used {
            Some(n) if n >= 90. => rgb(0xff6568),
            Some(n) if n >= 75. => rgb(0xeab308),
            None if provider["error"].is_string() => rgb(0xd3b66f),
            _ => self.green(),
        };
        let expiry_warning = collapsed && id == "codex" && data["credits"].as_f64().is_some_and(|n| n > 0.)
            && status_model::credit_expiring_soon(&data["creditExpiries"], now());
        let badge = data["planType"].as_str().or_else(|| data["level"].as_str()).unwrap_or("");
        let key = id.to_owned();
        let drag_id = id.to_owned();
        div().id(SharedString::from(format!("provider-header-{id}")))
            .group("provider-header").relative().pr(px(27.))
            .flex().flex_wrap().items_center().justify_between().gap(px(5.)).cursor_pointer()
            .text_size(px(f32::from(self.shell.font_size))).font_weight(FontWeight::SEMIBOLD)
            .child(div().flex().flex_wrap().min_w(px(0.)).items_center().gap(px(6.)).child(title.to_owned())
                .when(!badge.is_empty(), |el| el.child(div().px(px(5.)).py(px(1.))
                    .rounded(px(10.)).border_1().border_color(self.track()).text_size(px(10.))
                    .text_color(self.muted()).child(badge.to_uppercase()))))
            .child(div().flex().gap(px(6.)).items_center().text_size(px(f32::from(self.shell.font_size))).text_color(summary_color)
                .when(expiry_warning, |el| el.child(div().id("credit-expiry-warning").size(px(12.))
                    .rounded_full().bg(rgba(0x66aeff30)).flex().items_center().justify_center()
                    .pointer_hint("有重置券将在 24 小时内到期", self.light)
                    .child(div().size(px(6.)).rounded_full().bg(rgb(0x66aeff)))))
                .child(summary).child(div().text_size(px(11.)).text_color(self.muted()).child(if collapsed { "▸" } else { "▾" })))
            .child(div().id(SharedString::from(format!("reorder-{id}")))
                    .absolute().right(px(0.)).top(px(-2.)).px(px(5.)).py(px(2.))
                    .rounded(px(5.)).bg(self.track()).cursor_move().text_color(self.muted())
                    .opacity(0.).group_hover("provider-header", |style| style.opacity(1.))
                    .pointer_hint("拖动调整顺序", self.light)
                    .child("⠿")
                    .on_mouse_down(MouseButton::Left, cx.listener(move |deck, event: &MouseDownEvent, _, cx| {
                        deck.reorder_offsets.clear();
                        deck.reorder_landing = None;
                        deck.reorder_origin = deck.reorder_bounds.borrow().get(&drag_id).copied();
                        deck.reorder_dragged = Some(drag_id.clone());
                        deck.reorder_start = Some(event.position);
                        deck.reorder_pointer = Some(event.position);
                        deck.reorder_active = false;
                        cx.stop_propagation();
                    }))
                    .on_click(|_, _, cx| cx.stop_propagation()))
            .on_click(cx.listener(move |deck, _, _, cx| {
                if deck.gesture.moved() { return; }
                deck.auto_fit_pending = true;
                windows_shell::toggle(&mut deck.shell.collapsed, &key);
                deck.save_shell();
                cx.notify();
            }))
    }

    fn details_toggle(&self, id: &str, cx: &mut Context<Self>) -> Stateful<Div> {
        let open = self.shell.expanded_details.contains(id);
        let key = id.to_owned();
        self.setting_button(SharedString::from(format!("details-{id}")), if open { "收起额外用量" } else { "展开额外用量" }, open)
            .on_click(cx.listener(move |deck, _, _, cx| {
                windows_shell::toggle(&mut deck.shell.expanded_details, &key);
                deck.save_shell();
                cx.notify();
            }))
    }

    fn apply_quick_action(&mut self, action: QuickAction, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        match action {
            QuickAction::Refresh => { self.request_refresh(cx); return; }
            QuickAction::Interval(minutes) => { self.set_refresh_interval(minutes); self.rebuild_analysis(cx); }
            QuickAction::Settings => { self.open_settings(window, cx, false); return; }
            QuickAction::Hide => { let _ = windows_shell::hide(window); return; }
            QuickAction::Quit => { cx.quit(); return; }
            QuickAction::Provider(id) => windows_shell::toggle(&mut self.shell.hidden, &id),
            QuickAction::Balance => self.show_balance_forecast = !self.show_balance_forecast,
            QuickAction::Backfill => self.shell.balance_backfill = !self.shell.balance_backfill,
            QuickAction::Predict(mode) => self.change_mode(mode, cx),
            QuickAction::RateGuide => self.shell.show_recommended = !self.shell.show_recommended,
            QuickAction::DailyUsage(mode) => self.shell.daily_usage_mode = mode,
            QuickAction::WeeklyView(view) => {
                self.shell.weekly_view = view;
                self.chart_hover = None;
                self.auto_fit_pending = true;
            }
            QuickAction::LastWeek => { self.open_weekly_report(window, cx); return; }
            QuickAction::RateLog => self.shell.rate_log_scale = !self.shell.rate_log_scale,
            QuickAction::Footer => self.shell.footer_floating = !self.shell.footer_floating,
            QuickAction::BalanceSize(height) => {
                self.chart = height.is_some();
                if let Some(height) = height { self.shell.balance_height = height; }
            }
            QuickAction::RateSize(height) => {
                self.shell.rate_chart = height.is_some();
                if let Some(height) = height { self.shell.rate_height = height; }
                self.rebuild_analysis(cx);
            }
            QuickAction::Dates => self.shell.codex_daily = !self.shell.codex_daily,
            QuickAction::Pin => {
                let next = !self.shell.topmost;
                if windows_shell::topmost(window, next) {
                    self.shell.topmost = next;
                    if let Some(handle) = self.settings_window {
                        let _ = handle.update(cx, |_, panel, _| windows_shell::topmost(panel, next));
                    }
                } else { self.issue = Some("无法切换置顶"); }
            }
            QuickAction::Lock => {
                let next = !self.shell.locked;
                if windows_shell::set_resizable(window, !next) {
                    self.shell.locked = next;
                } else { self.issue = Some("无法切换锁定"); }
            }

        }
        self.save_shell();
        if let Some(handle) = self.settings_window {
            let _ = handle.update(cx, |_, window, _| window.refresh());
        }
        cx.notify();
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>, smoke: bool) {
        if let Some(handle) = self.settings_window
            && handle.update(cx, |_, win, _| { let _ = windows_shell::restore(win); }).is_ok()
        {
            return;
        }
        if self.settings_pending { return; }
        self.settings_window = None;
        self.settings_pending = true;
        let main = window.window_handle();
        let display_id = window.display(cx).map(|display| display.id());
        let settings_size = window.display(cx).map_or(size(px(500.), px(620.)), |display| {
            let area = display.visible_bounds().size;
            size(px((area.width.as_f32() - 24.).clamp(320., 500.)),
                 px((area.height.as_f32() - 24.).clamp(285., 620.)))
        });
        let pinned = self.shell.topmost;
        let extras = self.extras.clone();
        let fixture = self.fixture || smoke;
        let owner = cx.entity();
        // Finish the main-window event before constructing or reading the settings view.
        App::defer(cx, move |app| {
            let deck = owner.downgrade();
            let bounds = Bounds::centered(display_id, settings_size, app);
            let opening = app.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    display_id,
                    titlebar: Some(TitlebarOptions { appears_transparent: true, ..Default::default() }),
                    window_min_size: Some(size(px(320.), px(285.))),
                    ..Default::default()
                },
                move |window, cx| {
                    window.set_window_title("Quota Deck 设置");
                    // Keep settings above the pinned widget without changing its pin preference.
                    if pinned { let _ = windows_shell::topmost(window, true); }
                    let key = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("输入 API Key，不回填"));
                    let sources = if fixture {
                        Ok(vec![serde_json::json!({"id":"fixture","name":"合成供应商","url":"https://fixture.invalid/quota","revision":"fixture-revision","saved":false})])
                    } else { profile().and_then(|path| {
                        if matches!(path.join("extra-providers.json").try_exists(), Ok(false)) { Ok(Vec::new()) }
                        else { extras.list(&path) }
                    }) };
                    let (sources, status) = match sources {
                        Ok(sources) => (sources, String::new()),
                        Err(error) => (Vec::new(), error.to_owned()),
                    };
                    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().ok();
                    let selected = sources.first().and_then(|s|s["id"].as_str()).map(str::to_owned);
                    let form = settings::ProviderForm::new(window, cx, fixture);
                    let early = settings::EarlyResetForm::new(&deck, window, cx);
                    cx.new(|_| settings::SettingsPanel { deck, main, extras, key, form, early, sources, selected,
                        review: None, status, pending: false, runtime, fixture })
                },
            );
            app.spawn(async move |cx| {
                let opened = opening.await;
                let _ = cx.update(move |app| {
                    if smoke {
                        let handle = opened.expect("separate settings window");
                        assert_ne!(AnyWindowHandle::from(handle).window_id(), main.window_id());
                        handle.update(app, |_, settings, _| settings.remove_window()).unwrap();
                        app.quit();
                        return;
                    }
                    owner.update(app, |deck, cx| {
                        deck.settings_pending = false;
                        match opened {
                            Ok(handle) => deck.settings_window = Some(handle),
                            Err(_) => deck.issue = Some("无法打开设置窗口"),
                        }
                        cx.notify();
                    });
                });
            }).detach();
        });
    }

    fn setting_button(&self, id: impl Into<ElementId>, label: &'static str, selected: bool) -> Stateful<Div> {
        let hover = self.track();
        div()
            .id(id)
            .flex_none()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .px(px(7.))
            .py(px(5.))
            .rounded(px(7.))
            .border_1()
            .border_color(if selected { self.green() } else { self.track() })
            .bg(if selected { self.green().opacity(0.12) } else { self.track().opacity(0.35) })
            .text_color(if selected { self.green() } else { self.ink() })
            .hover(move |style| style.bg(hover))
            .child(label)
    }
    fn footer_button(&self, id: &'static str, label: &'static str, icon: &'static [u8]) -> Stateful<Div> {
        let hover = self.track();
        div().id(id).flex_none().cursor_pointer().px(px(4.)).py(px(2.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .rounded(px(4.)).text_color(self.ink()).role(Role::Button).aria_label(label)
            .pointer_hint(label, self.light)
            .hover(move |style| style.bg(hover))
            .child(Icon::default().data(icon).size(px(16.)))
    }

}

impl Render for Deck {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // On Windows, WM_MOUSELEAVE updates GPUI's hover flag and refreshes the
        // window without necessarily dispatching a final move or MouseExitEvent.
        if !window.is_window_hovered() {
            self.chart_hover = None;
        }
        let force_fit = std::mem::take(&mut self.auto_fit_pending);
        let can_fit = !self.reorder_active && (force_fit || !self.busy);
        let fit = self.layout_fit.clone();
        let measured_footer = Rc::new(Cell::new(None));
        if self.smoke {
            self.smoke = false;
            let data = &self.snapshot["providers"]["codex"]["data"];
            let meters: Vec<_> = model::meters(data).collect();
            assert_eq!(meters.len(), 2);
            assert_eq!(model::balance_runs(&self.snapshot, &meters[1]).len(), 2);
            let at = now();
            let end = meters[1].reset_at.unwrap();
            let period = meters[1].period_ms.unwrap();
            let days = chart_parity::day_segments(end, period, at);
            assert!(days.len() >= 7 && days.iter().filter(|day| day.today).count() == 1);
            assert!(chart_parity::balance_forecast(&self.snapshot, &meters[1], at, 5).is_some());
            for mode in Mode::ALL {
                let forecast = forecast::calculate(&self.snapshot, mode, at).expect("forecast fixture");
                let mut rate = rate_model::chart(&self.snapshot, &meters[1], at, false).expect("native rate fixture");
                let guide = forecast.iter().find(|plot| Some(plot.id.as_str()) == meters[1].id.as_deref())
                    .expect("forecast for weekly window");
                assert_eq!(Some(guide.reset_at), meters[1].reset_at);
                assert_eq!(rate.with_projection(guide).is_empty(), mode == Mode::Off);
            }
            cx.on_next_frame(window, |deck, window, cx| {
                assert!(windows_shell::topmost(window, true));
                assert!(windows_shell::is_topmost(window));
                assert!(windows_shell::topmost(window, false));
                assert!(!windows_shell::is_topmost(window));
                assert!(deck.tray.is_some(), "native notification-area icon");
                assert!(windows_shell::hide(window));
                assert!(windows_shell::restore_widget(window, deck.shell.topmost));
                assert!(windows_shell::is_topmost(window));
                deck.open_settings(window, cx, true);
            });
        }
        let codex = &self.snapshot["providers"]["codex"];
        let glm = &self.snapshot["providers"]["glm"];
        let has_custom = self.suppliers.iter().any(|s| s.meta["visible"] != false &&
            s.meta["id"].as_str().is_some_and(|id| !self.shell.hidden.contains(id)));
        let show_glm = !self.shell.hidden.contains("glm");
        let show_codex = !self.shell.hidden.contains("codex") || (!show_glm && !has_custom);
        let mut cd = self.card_frame().child(self.provider_header("codex", "OpenAI Codex", codex, cx));
        if show_codex && !self.shell.collapsed.contains("codex") {
            if let Some(s) = codex["error"].as_str() {
                cd = cd.child(s.to_owned());
            } else if self.busy && codex["data"].is_null() {
                cd = cd.child("正在读取额度…");
            }
            let at = now();
            for m in model::meters(&codex["data"]) {
                let credit = Span::for_meter(&m, false)
                    .and_then(|s| CreditView::available(s, &codex["data"], at, self.early_reset(at).map(|entry| entry.at)));
                let focus = credit.and_then(|v| v.focus(self.shell.weekly_view));
                let days = match (focus, m.reset_at, m.period_ms) {
                    (Some(v), _, _) => v.ticks(at),
                    (_, Some(end), Some(period)) if period == 5 * 3_600_000 =>
                        chart_parity::hour_segments(end, period, at),
                    (_, Some(end), Some(period)) if self.shell.codex_daily && period == 7 * 24 * 3_600_000 =>
                        chart_parity::day_segments(end, period, at),
                    _ => Vec::new(),
                };
                cd = cd.child(if credit.is_some() { self.credit_heading(&m, cx) }
                    else { self.meter_heading(&m, !days.is_empty()) });
                if self.chart {
                    cd = cd.child(self.chart(&m, at, false, focus, cx));
                }
                if self.shell.rate_chart {
                    cd = cd.child(self.rate_chart(&m, at, None, false, focus, cx));
                }
                cd = cd.child(self.meter_calendar(&m, days, at, &codex["data"]["creditExpiries"], focus));
            }
            if let Some(n) = codex["data"]["credits"].as_f64() {
                let label = if n > 0. {
                    status_model::credit_expiry_label(&codex["data"]["creditExpiries"], at)
                } else { "重置券".into() };
                let details = status_model::credit_details(&codex["data"]["creditExpiries"],
                    n.max(0.) as usize, chart_parity::local_date_label);
                cd = cd.child(div().id("codex-credits").flex().justify_between().gap(px(8.))
                    .child(label).child(div().id("codex-credit-details").when(n > 0., |el| el.underline()
                        .pointer_hint(details, self.light))
                        .child(format!("共 {n} 张可用"))));
            }
            if let Some(n) = self.snapshot["historyNotice"].as_str().filter(|_| self.snapshot["observer"] != true) {
                cd = cd.child(n.to_owned());
            }
        }
        let mut gl = self.card_frame().child(self.provider_header("glm", "GLM Coding Plan", glm, cx));
        if show_glm && !self.shell.collapsed.contains("glm") {
            if let Some(s) = glm["error"].as_str() {
                gl = gl.child(s.to_owned());
            } else if self.busy && glm["data"].is_null() {
                gl = gl.child("正在读取额度…");
            }
            if let Some(used) = glm["data"]["tokenWindow"]["usedPercent"].as_f64() {
                let m = Meter {
                    label: "5h 窗口".into(),
                    remaining: 100. - used,
                    reset_at: glm["data"]["tokenWindow"]["resetAt"].as_u64(),
                    id: None,
                    period_ms: None,
                };
                gl = gl.child(self.meter(&m));
            }
            let others = glm["data"]["others"].as_array();
            if others.is_some_and(|rows| !rows.is_empty()) {
                gl = gl.child(self.details_toggle("glm", cx));
            }
            for other in others.filter(|_| self.shell.expanded_details.contains("glm")).into_iter().flatten() {
                if let (Some(label), Some(a), Some(total)) = (
                    other["label"].as_str(),
                    other["current"].as_f64(),
                    other["total"].as_f64(),
                ) {
                    gl = gl.child(format!("{label} · {a} / {total}（剩 {}）",
                        other["remaining"].as_f64().unwrap_or_else(|| (total - a).max(0.))));
                }
            }
        }
        let custom: Vec<_> = self
            .suppliers
            .iter()
            .filter_map(|item| {
                let id = item.meta["id"].as_str()?;
                if item.meta["visible"] == false || self.shell.hidden.contains(id) { return None; }
                let name = item.meta["name"].as_str().unwrap_or("自定义供应商");
                let mut card = self.card_frame().child(self.provider_header(id, name, &item.provider, cx));
                if self.shell.collapsed.contains(id) { return Some((id.to_owned(), card.into_any_element())); }
                let open = self.shell.expanded_details.contains(id);
                let data = &item.provider["data"];
                let details = data["details"].as_array();
                if let Some(e) = item.provider["error"].as_str() {
                    card = card.child(e.to_owned());
                }
                for m in model::meters(data).take(if open { 3 } else { 1 }) {
                    card = card.child(self.meter(&m));
                    if let Some(id) = item.meta["id"].as_str() {
                        if self.chart && item.meta["display"]["balance"] == true {
                            if let Some(a) = self.analyzed(id,&m,false).filter(|a| !a.facts.history.runs.is_empty()) {
                                card = card.child(self.balance_plot(a));
                            }
                        }
                        if self.shell.rate_chart && item.meta["display"]["rate"] == true {
                            card = card.child(self.rate_chart(&m, now(), Some(id), false, None, cx));
                        }
                    }
                }
                if model::meters(data).nth(1).is_some() || details.is_some_and(|rows| !rows.is_empty()) {
                    card = card.child(self.details_toggle(id, cx));
                }
                if open {
                    for row in details.into_iter().flatten() {
                        if let (Some(label), Some(a), Some(total)) = (row["label"].as_str(),
                            row["current"].as_f64(), row["total"].as_f64()) {
                            let remaining = row["remaining"].as_f64().unwrap_or_else(|| (total-a).max(0.));
                            card = card.child(format!("{label} · {a} / {total}（剩 {remaining}）"));
                        }
                    }
                }
                Some((id.to_owned(), card.into_any_element()))
            })
            .collect();
        let status = if self.busy {
            "刷新中…".to_owned()
        } else {
            let updated = [codex, glm].iter().filter_map(|provider| provider["dataAt"].as_u64()).max()
                .and_then(chart_parity::local_reset_label)
                .and_then(|s| s.split_once(' ').map(|(_, time)| format!("更新 {time}")))
                .unwrap_or_else(|| "等待可用额度数据".to_owned());
            match self.next_refresh_at {
                Some(next) if self.snapshot["takeoverAt"].is_u64() =>
                    format!("已接管 · {}", status_model::refresh_countdown(next, now())),
                _ if self.snapshot["observer"] == true => format!("只读跟随 · {updated}"),
                Some(next) => format!("{updated} · {}", status_model::refresh_countdown(next, now())),
                None => updated,
            }
        };
        let footer_height = measured_footer.clone();
        let footer_floating = self.shell.footer_floating;
        let footer = div()
            .relative()
            .flex_none()
            .flex()
            .w_full()
            .items_center()
            .gap(px(4.))
            .px(px(6.))
            .py(px(3.))
            .rounded(px(9.))
            .bg(self.footer_fill())
            .when(footer_floating, |el| el.opacity(0.).group_hover("widget-resize", |style| style.opacity(1.)))
            .text_size(px(12.))
            .child(
                div()
                    .flex_1()
                    .px(px(4.))
                    .text_color(self.muted())
                    .child(status),
            )
            .child(
                self.footer_button("lock", if self.shell.locked { "解锁位置和大小" } else { "锁定位置和大小" },
                    if self.shell.locked { LOCK_ICON } else { UNLOCK_ICON })
                    .on_click(cx.listener(|deck, _, window, cx| {
                        let next = !deck.shell.locked;
                        if windows_shell::set_resizable(window, !next) {
                            deck.shell.locked = next;
                            deck.save_shell();
                        } else {
                            deck.issue = Some("无法切换锁定");
                        }
                        cx.notify();
                    })),
            )
            .child(
                self.footer_button("refresh", "立即刷新", REFRESH_ICON)
                    .on_click(cx.listener(Self::refresh)),
            )
            .child(self.footer_button("settings", "设置", SETTINGS_ICON)
                .on_click(cx.listener(|deck, _, window, cx| deck.open_settings(window, cx, false))))
            .on_prepaint(move |bounds, _, _| footer_height.set(Some(bounds.size.height.as_f32())));
        let mut card_content = div()
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(14.))
            .children(self.issue.map(|issue| {
                div().px(px(8.)).py(px(4.)).rounded(px(6.)).bg(self.panel()).child(issue)
            }));
        let mut card_items: Vec<(String, AnyElement)> = Vec::new();
        if show_codex { card_items.push(("codex".into(), cd.into_any_element())); }
        if show_glm { card_items.push(("glm".into(), gl.into_any_element())); }
        card_items.extend(custom);
        self.reorder_bounds.borrow_mut().retain(|id, _| card_items.iter().any(|(visible, _)| visible == id));
        let order = self.reorder_preview.as_ref().unwrap_or(&self.shell.order);
        card_items.sort_by_key(|(id, _)| order.iter().position(|saved| saved == id).unwrap_or(usize::MAX));
        let mut floating_card = None;
        for (id, card) in card_items {
            let measured_id = id.clone();
            let measured_bounds = self.reorder_bounds.clone();
            let offset = self.reorder_offsets.get(&id).copied().unwrap_or(0.);
            let revision = self.reorder_revision;
            let landing_x = self.reorder_landing.as_ref().filter(|(landed, _)| landed == &id).map_or(0., |(_, x)| *x);
            let dragged = self.reorder_active && self.reorder_dragged.as_deref() == Some(id.as_str());
            let content = if dragged {
                if let (Some(origin), Some(start), Some(pointer), Some(container)) =
                    (self.reorder_origin, self.reorder_start, self.reorder_pointer, self.reorder_container.get()) {
                    floating_card = Some(div().absolute()
                        .left(origin.left() - container.left() + pointer.x - start.x)
                        .top(origin.top() - container.top() + pointer.y - start.y)
                        .w(origin.size.width).child(card));
                    div().h(origin.size.height).into_any_element()
                } else { card }
            } else { card };
            let animated = div().relative().child(content);
            card_content = card_content.child(div().id(SharedString::from(format!("provider-drop-{id}")))
                .on_prepaint(move |rect, _, _| { measured_bounds.borrow_mut().insert(measured_id.clone(), rect); })
                .child(animated.with_animation(
                    SharedString::from(format!("provider-shift-{id}-{revision}")),
                    Animation::new(Duration::from_millis(180)).with_easing(|t| 1. - (1. - t).powi(3)),
                    move |el, progress| el.top(px(offset * (1. - progress))).left(px(landing_x * (1. - progress))),
                )));
        }
        if let Some(card) = floating_card { card_content = card_content.child(card); }
        let measured_container = self.reorder_container.clone();
        let measured_cards = Rc::new(Cell::new(None));
        let cards_height = measured_cards.clone();
        let card_content = card_content.on_prepaint(move |bounds, _, _| {
            measured_container.set(Some(bounds));
            cards_height.set(Some(bounds.size.height.as_f32()));
        });
        // The footer is always in flow. Flex reserves its actual height even
        // when it is invisible, including wrapped text on narrow windows.
        let cards = div().id("quota-deck-scroll").flex().flex_col().min_h(px(0.))
            .when(!footer_floating, |el| el.flex_1())
            .when(footer_floating, |el| el.flex_initial())
            .overflow_y_scroll().px(px(10.)).py(px(widget_layout::CARD_INSET)).child(card_content);
        let menu_deck = cx.entity();
        let mut menu_providers = vec![("codex".to_owned(), "Codex".to_owned()),
            ("glm".to_owned(), "GLM Coding Plan".to_owned())];
        menu_providers.extend(self.suppliers.iter().filter_map(|supplier| {
            if supplier.meta["visible"] == false { return None; }
            Some((supplier.meta["id"].as_str()?.to_owned(),
                supplier.meta["name"].as_str().unwrap_or("自定义供应商").to_owned()))
        }));
        let hidden = self.shell.hidden.clone();
        let visible = menu_providers.iter().filter(|(id, _)| !hidden.contains(id)).count();
        let daily = self.shell.codex_daily;
        let weekly_view = self.shell.weekly_view;
        let chart = self.chart;
        let balance = self.show_balance_forecast;
        let backfill = self.shell.balance_backfill;
        let balance_height = self.shell.balance_height;
        let rate_height = self.shell.rate_height;
        let rate_chart = self.shell.rate_chart;
        let rate_guide = self.shell.show_recommended;
        let rate_log = self.shell.rate_log_scale;
        let daily_usage = self.shell.daily_usage_mode;
        let selected_mode = self.mode;
        let pinned = self.shell.topmost;
        let locked = self.shell.locked;
        let floating_footer = self.shell.footer_floating;
        let busy = self.busy;
        let refresh_minutes = self.shell.refresh_minutes;
        let can_hide = self.tray.is_some();
        // No fill on the window-sized root or its scrolling stack. Individual
        // cards and the status bar are the only background surfaces.
        div()
            .id("quota-widget")
            .group("widget-resize")
            .key_context("QuotaDeck")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|deck, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "f10" && event.keystroke.modifiers.shift {
                    deck.open_settings(window, cx, false);
                    cx.stop_propagation();
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .gap(px(widget_layout::FOOTER_GAP))
            .p(px(widget_layout::FRAME_INSET))
            .text_size(px(f32::from(self.shell.font_size)))
            .text_color(self.ink())
            .relative()
            .when(!locked, |root| root.border(px(widget_layout::BORDER)).border_dashed().border_color(gpui_kit::transparent_black())
                .hover(|style| style.border_color(rgba(0x758496c0)))
                .children([(true, true), (true, false), (false, true), (false, false)].into_iter().map(|(top, left)| {
                    div().absolute().size(px(8.)).bg(rgba(0x758496dd)).border_1().border_color(rgba(0xffffff99)).invisible()
                        .group_hover("widget-resize", |style| style.visible())
                        .when(top, |el| el.top(px(0.))).when(!top, |el| el.bottom(px(0.)))
                        .when(left, |el| el.left(px(0.))).when(!left, |el| el.right(px(0.)))
                })))
            .child(cards)
            .child(footer)
            .on_prepaint(move |_, window, cx| {
                if !can_fit { return; }
                let (Some(cards), Some(footer)) = (measured_cards.get(), measured_footer.get()) else { return; };
                let work_area = window.display(cx).map_or(960., |d| d.visible_bounds().size.height.as_f32());
                let viewport = window.viewport_size();
                let desired = widget_layout::height(cards, footer, locked, work_area);
                let mut state = fit.get();
                let next = state.resize(desired, viewport.height.as_f32(), force_fit, (work_area * 0.75).floor());
                fit.set(state);
                if let Some(height) = next {
                    // Schedule after this layout, even if input stops and there is no next paint.
                    window.defer(cx, move |window, _| {
                        if window.viewport_size() == viewport {
                            window.resize(size(viewport.width, px(height)));
                        }
                    });
                }
            })
            .on_mouse_down(MouseButton::Left, cx.listener(|deck, event: &MouseDownEvent, _, _| {
                deck.gesture.press(event.position.x.as_f32(), event.position.y.as_f32(), deck.shell.locked);
            }))
            .on_mouse_move(cx.listener(|deck, event: &MouseMoveEvent, window, cx| {
                if let (Some(id), Some(start)) = (deck.reorder_dragged.clone(), deck.reorder_start) {
                    if event.dragging() {
                        let distance = (event.position.x - start.x).as_f32().hypot((event.position.y - start.y).as_f32());
                        if distance >= 4. || deck.reorder_active {
                            deck.reorder_active = true;
                            deck.reorder_pointer = Some(event.position);
                            deck.preview_reorder(&id, event.position.y);
                            cx.notify();
                        }
                    }
                    return;
                }
                if deck.gesture.movement(event.position.x.as_f32(), event.position.y.as_f32(), event.dragging())
                    && !windows_shell::begin_window_drag(window)
                {
                    deck.issue = Some("无法拖动窗口");
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|deck, event: &MouseUpEvent, _, cx| {
                if deck.reorder_active {
                    let valid = deck.reorder_bounds.borrow().values().any(|bounds| bounds.contains(&event.position));
                    if valid {
                        if let Some(mut order) = deck.reorder_preview.take() {
                            for id in &deck.shell.order { if !order.contains(id) { order.push(id.clone()); } }
                            deck.shell.order = order;
                            deck.save_shell();
                        }
                        if let (Some(id), Some(origin), Some(start), Some(pointer)) =
                            (deck.reorder_dragged.clone(), deck.reorder_origin, deck.reorder_start, deck.reorder_pointer) {
                            if let Some(target) = deck.reorder_bounds.borrow().get(&id).copied() {
                                let dy = (origin.top() + pointer.y - start.y - target.top()).as_f32();
                                let dx = (origin.left() + pointer.x - start.x - target.left()).as_f32();
                                deck.reorder_offsets.clear(); deck.reorder_offsets.insert(id.clone(), dy);
                                deck.reorder_landing = Some((id, dx));
                                deck.reorder_revision = deck.reorder_revision.wrapping_add(1);
                            }
                        }
                    } else {
                        deck.reorder_offsets.clear(); deck.reorder_landing = None;
                    }
                    cx.notify();
                }
                deck.reorder_preview = None; deck.reorder_dragged = None; deck.reorder_start = None;
                deck.reorder_pointer = None; deck.reorder_origin = None; deck.reorder_active = false;
                deck.gesture.release();
            }))
            .on_action(cx.listener(|deck, _: &LockWidget, window, cx| {
                if !deck.shell.locked {
                    if windows_shell::set_resizable(window, false) {
                        deck.shell.locked = true;
                        deck.gesture.release();
                        deck.save_shell();
                    } else { deck.issue = Some("无法锁定窗口"); }
                    cx.notify();
                }
            }))
            .context_menu(move |menu, window, cx| {
                let deck = menu_deck.clone();
                let providers = menu_providers.clone();
                let hidden = hidden.clone();
                menu.item(menu_item(deck.clone(), QuickAction::Refresh, "立即刷新".into(), false, !busy))
                    .submenu("刷新间隔", window, cx, {
                        let deck = menu_deck.clone();
                        move |mut menu, _, _| {
                            for minutes in [1, 5, 10, 30] {
                                menu = menu.item(menu_item(deck.clone(), QuickAction::Interval(minutes),
                                    format!("{minutes} 分钟"), refresh_minutes == minutes, true));
                            }
                            menu
                        }
                    })
                    .separator()
                    .submenu("显示供应商", window, cx, {
                        let deck = menu_deck.clone();
                        move |mut menu, _, _| {
                        for (id, name) in &providers {
                            let shown = !hidden.contains(id);
                            menu = menu.item(menu_item(deck.clone(), QuickAction::Provider(id.clone()), name.clone(), shown, !shown || visible > 1));
                        }
                        menu
                        }
                    })
                    .submenu("Codex", window, cx, {
                        let deck = menu_deck.clone();
                        move |menu, _, _| menu
                            .item(menu_item(deck.clone(), QuickAction::WeeklyView(Zoom::Week), "整周视图".into(), weekly_view == Zoom::Week, true))
                            .item(menu_item(deck.clone(), QuickAction::WeeklyView(Zoom::UntilExpiry), "重置前视图".into(), weekly_view == Zoom::UntilExpiry, true))
                            .separator()
                            .item(menu_item(deck.clone(), QuickAction::Dates, "按天显示".into(), daily, true))
                            .item(menu_item(deck.clone(), QuickAction::LastWeek, "上周用量与导出…".into(), false, true))
                    })
                    .submenu("余额趋势图", window, cx, {
                        let deck = menu_deck.clone();
                        move |mut menu, _, _| {
                            for (label, height) in [("关闭", None), ("低", Some(ChartHeight::Low)),
                                ("中", Some(ChartHeight::Medium)), ("高", Some(ChartHeight::High))] {
                                let checked = if let Some(h) = height { chart && balance_height == h } else { !chart };
                                menu = menu.item(menu_item(deck.clone(), QuickAction::BalanceSize(height), label.into(), checked, true));
                            }
                            menu.separator().item(menu_item(deck.clone(), QuickAction::Balance, "显示预测线".into(), balance, true))
                                .item(menu_item(deck.clone(), QuickAction::Backfill, "回溯到 100%".into(), backfill, true))
                        }
                    })
                    .submenu("消耗速率图", window, cx, {
                        let deck = menu_deck.clone();
                        move |mut menu, window, cx| {
                            for (label, height) in [("关闭", None), ("低", Some(ChartHeight::Low)),
                                ("中", Some(ChartHeight::Medium)), ("高", Some(ChartHeight::High))] {
                                let checked = if let Some(h) = height { rate_chart && rate_height == h } else { !rate_chart };
                                menu = menu.item(menu_item(deck.clone(), QuickAction::RateSize(height), label.into(), checked, true));
                            }
                            let daily_deck = deck.clone();
                            menu.separator().item(menu_item(deck.clone(), QuickAction::RateGuide, "显示自定义供应商推荐线".into(), rate_guide, true))
                                .submenu("每日消耗量", window, cx, move |mut menu, _, _| {
                                    for (label, mode) in [("关闭", DailyUsageMode::Off), ("开启（%）", DailyUsageMode::Percent), ("开启（% / h）", DailyUsageMode::Rate)] {
                                        menu = menu.item(menu_item(daily_deck.clone(), QuickAction::DailyUsage(mode), label.into(), daily_usage == mode, true));
                                    }
                                    menu
                                })
                                .item(menu_item(deck.clone(), QuickAction::RateLog, "对数坐标".into(), rate_log, true))

                        }
                    })
                    .submenu("Codex 消耗预测", window, cx, {
                        let deck = menu_deck.clone();
                        move |mut menu, _, _| {
                            for mode in Mode::ALL {
                                menu = menu.item(menu_item(deck.clone(), QuickAction::Predict(mode), mode.label().into(), selected_mode == mode, true));
                            }
                            menu
                        }
                    })
                    .submenu("窗口", window, cx, {
                        let deck = menu_deck.clone();
                        move |menu, _, _| menu
                            .item(menu_item(deck.clone(), QuickAction::Pin, "始终置顶".into(), pinned, true))
                            .item(menu_item(deck.clone(), QuickAction::Lock, "锁定位置和大小".into(), locked, true))
                            .item(menu_item(deck.clone(), QuickAction::Footer, "状态栏悬浮显示".into(), floating_footer, true))
                    })
                    .separator()
                    .item(menu_item(menu_deck.clone(), QuickAction::Settings, "设置…".into(), false, true))
                    .item(menu_item(menu_deck.clone(), QuickAction::Hide, "隐藏到托盘".into(), false, can_hide))
                    .item(menu_item(menu_deck.clone(), QuickAction::Quit, "退出".into(), false, true))
            })
    }
}

pub fn run() {
    let smoke = std::env::args().any(|a| a == "--smoke-test");
    let fixture = cfg!(debug_assertions) && std::env::args().any(|a| a == "--fixture-test");
    let wake = if smoke || fixture { None } else {
        match windows_shell::single_instance() {
            Ok(Some(wake)) => Some(wake),
            Ok(None) => return,
            Err(err) => {
                eprintln!("GPUI instance initialization failed: {err}");
                std::process::exit(1);
            }
        }
    };
    let test_secondary = std::env::args().any(|a| a == "--test-secondary-display");
    gpui_kit::application().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        cx.bind_keys([KeyBinding::new("escape", LockWidget, Some("QuotaDeck"))]);
        // A transparent GPUI window without the Base Root's opaque theme background.
        let display_id = if test_secondary {
            let primary = cx.primary_display().map(|display| display.id());
            cx.displays().into_iter().find(|display| Some(display.id()) != primary)
                .map(|display| display.id())
        } else { None };
        let bounds = Bounds::centered(display_id, size(px(392.), px(440.)), cx);
        let opening = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                display_id,
                titlebar: None,
                show: false,
                focus: false,
                window_background: WindowBackgroundAppearance::Transparent,
                window_min_size: Some(size(px(342.), px(widget_layout::MIN_HEIGHT))),
                ..Default::default()
            },
            move |window, cx| {
                cx.new(|cx| {
                    let shell = if smoke || fixture {
                        windows_shell::Preferences::default()
                    } else {
                        windows_shell::Preferences::load()
                    };
                    let light = if shell.follow_system {
                        ThemeMode::from(window.appearance()) == ThemeMode::Light
                    } else { shell.light };
                    apply_theme(light, cx);
                    let mode = if smoke || fixture { Mode::default() } else {
                        settings_path().as_deref().and_then(read_mode)
                            .or_else(|| profile().ok().and_then(|p| read_mode(&p.join("layout.json"))))
                            .unwrap_or_else(|| if shell.show_recommended { Mode::default() } else { Mode::Off })
                    };
                    let focus = cx.focus_handle();
                    focus.focus(window, cx);
                    let snapshot = Arc::new(model::startup_snapshot(smoke || fixture, now()));
                    let mut view = Deck {
                        focus,
                        dataset: Arc::new(Dataset::codex(&snapshot)),
                        snapshot,
                        display_owner: None,
                        display_scope: (smoke || fixture).then(|| "gpui-demo".to_owned()),
                        mode,
                        analysis_revision: 0,
                        supplier_revision: 0,
                        analysis: HashMap::new(),
                        runtime: None,
                        shell: shell.clone(),
                        tray: None,
                        extras: Arc::new(ExtraService::default()),
                        suppliers: vec![],
                        extra_history: Default::default(),
                        collector: Arc::default(),
                        busy: false,
                        refresh_queued: false,
                        gesture: WindowGesture::default(),
                        reorder_preview: None,
                        reorder_dragged: None,
                        reorder_bounds: Rc::new(RefCell::new(HashMap::new())),
                        reorder_offsets: HashMap::new(),
                        reorder_revision: 0,
                        reorder_start: None,
                        reorder_pointer: None,
                        reorder_origin: None,
                        reorder_active: false,
                        reorder_container: Rc::new(Cell::new(None)),
                        reorder_landing: None,
                        chart_hover: None,
                        rate_axes: RefCell::default(),
                        next_refresh_at: None,
                        auto_fit_pending: smoke || fixture,
                        layout_fit: Rc::default(),
                        light,
                        chart: shell.chart,
                        show_balance_forecast: shell.show_balance_forecast,
                        settings_window: None,
                        settings_pending: false,
                        smoke,
                        fixture,
                        issue: None,
                    };
                    if !smoke && !fixture {
                        view.request_refresh(cx);
                    }
                    view.start_shell(window, cx, wake);
                    if fixture || smoke { view.rebuild_analysis(cx); }
                    if !smoke { view.start_analysis_clock(cx); }
                    view
                })
            },
        );
        cx.spawn(async move |_| {
            if let Err(err) = opening.await {
                eprintln!("GPUI window initialization failed: {err}");
                std::process::exit(1);
            }
        })
        .detach();
    });
}
