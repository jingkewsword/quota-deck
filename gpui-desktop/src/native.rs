mod settings;
use crate::{
    chart_parity,
    chart_view,
    forecast::{self, Mode, ModeLabel, RatePlot},
    history_model::{self, Span},
    interaction_model::WindowGesture,
    model::{self, Meter},
    rate_model::{self, DailyUsageMode},
    status_model,
    windows_shell::{self, CardOpacity, ChartHeight, TrayAction},
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::{Icon, menu::{ContextMenuExt, PopupMenuItem}, theme::{Theme, ThemeMode}, tooltip::Tooltip};
use gpui_kit::component::input::InputState;
use quota_deck_core::{extra_service::ExtraService, providers};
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
    Refresh, Interval(u64), Provider(String), Balance, Backfill, RateGuide, RateLog, Footer, DailyUsage(DailyUsageMode), LastWeek, Predict(Mode),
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
    left: i32,
}

fn chart_id(kind: &str, meter: &Meter, previous: bool) -> String {
    format!("{kind}-plot-{}-{}", meter.id.as_deref().unwrap_or("window"),
        if previous { "previous" } else { "current" })
}

struct Deck {
    focus: FocusHandle,
    snapshot: Arc<Value>,
    mode: Mode,
    forecast_revision: u64,
    plots: Vec<RatePlot>,
    runtime: Option<tokio::runtime::Runtime>,
    shell: windows_shell::Preferences,
    tray: Option<tray_icon::TrayIcon>,
    extras: Arc<ExtraService>,
    suppliers: Vec<Supplier>,
    extra_history: quota_model::supplier::SupplierHistory,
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
    next_refresh_at: Option<u64>,
    auto_fit_pending: bool,
    initial_fit_done: bool,
    light: bool,
    chart: bool,
    show_balance_forecast: bool,
    settings_window: Option<WindowHandle<settings::SettingsPanel>>,
    settings_pending: bool,
    smoke: bool,
    fixture: bool,
    issue: Option<&'static str>,
}
struct Supplier {
    meta: Value,
    provider: Value,
}

async fn approved_sources(service: Arc<ExtraService>, profile: Option<PathBuf>) -> Vec<Supplier> {
    let Some(profile) = profile else {
        return Vec::new();
    };
    let sources = service.list(&profile).unwrap_or_default();
    let mut result = Vec::new();
    // The core re-checks each approval before sending a request. The frontend
    // never looks up a Key or authorizes an unapproved provider.
    for group in sources.chunks(4) {
        let mut tasks = tokio::task::JoinSet::new();
        for meta in group.iter().cloned() {
            let service = service.clone();
            let path = profile.clone();
            tasks.spawn(async move {
                let (Some(id), Some(rev)) = (meta["id"].as_str(), meta["revision"].as_str()) else {
                    return None;
                };
                if meta["saved"] != true {
                    let message = if meta["needsReview"] == true {
                        "授权需要重新核对，请在设置中处理"
                    } else {
                        "尚未授权，请在设置中配置"
                    };
                    return Some(Supplier { meta, provider: serde_json::json!({"data":null,"error":message}) });
                }
                let provider = match service.refresh(&path, id, rev).await {
                    Ok(row) => row["provider"].clone(),
                    Err(error) => serde_json::json!({"data":null,"error":error}),
                };
                Some(Supplier { meta, provider })
            });
        }
        while let Some(item) = tasks.join_next().await {
            if let Ok(Some(item)) = item {
                result.push(item);
            }
        }
    }
    result.sort_by(|a, b| a.meta["id"].as_str().cmp(&b.meta["id"].as_str()));
    result
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn profile() -> Result<PathBuf, &'static str> {
    let (var, suffix) = if std::env::var_os("QUOTA_DECK_USER_DATA_DIR").is_some() {
        ("QUOTA_DECK_USER_DATA_DIR", None)
    } else {
        ("APPDATA", Some("quota-deck-community"))
    };
    let p = std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or("原版数据目录无效")?;
    Ok(match suffix {
        Some(s) => p.join(s),
        None => p,
    })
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
    fn rebuild_forecast(&mut self, cx: &mut Context<Self>) {
        self.forecast_revision = self.forecast_revision.wrapping_add(1);
        let at = now();
        let live_at = self.snapshot["providers"]["codex"]["dataAt"].as_u64();
        let expired = live_at.is_some_and(|t| at.saturating_sub(t) > self.shell.refresh_minutes * 90_000);
        if self.shell.show_last_week || !self.shell.rate_chart || self.mode == Mode::Off || expired
        {
            self.plots.clear();
            return;
        }
        let revision = self.forecast_revision;
        let snapshot = self.snapshot.clone();
        let mode = self.mode;
        let weighted = self.shell.weighted;
        let task = cx.background_executor().spawn(async move {
            quota_deck_forecast::calculate_with_options(&snapshot, mode, at, weighted)
        });
        cx.spawn(async move |view, cx| {
            let plots = task.await.unwrap_or_default();
            let _ = view.update(cx, |view, cx| {
                if view.forecast_revision == revision {
                    view.plots = plots;
                    cx.notify();
                }
            });
        }).detach();
    }

    fn start_forecast_clock(&self, cx: &mut Context<Self>) {
        let executor = cx.background_executor().clone();
        cx.spawn(async move |view, cx| {
            loop {
                executor.timer(Duration::from_secs(60)).await;
                if view.update(cx, |view, cx| {
                    if !view.busy { view.rebuild_forecast(cx); }
                }).is_err() { break; }
            }
        }).detach();
    }

    fn change_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if self.mode == mode { return; }
        self.mode = mode;
        self.plots.clear();
        self.rebuild_forecast(cx);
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
    fn set_refresh_interval(&mut self, minutes: u64) {
        if ![1, 5, 10, 30].contains(&minutes) { return; }
        self.shell.refresh_minutes = minutes;
        if !self.busy { self.next_refresh_at = Some(now().saturating_add(minutes * 60_000)); }
    }
    fn refresh(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.request_refresh(cx);
    }
    fn apply_suppliers(&mut self, items: Vec<Supplier>) {
        self.extra_history.retain(|id| items.iter().any(|item| item.meta["id"] == id));
        for item in &items {
            self.extra_history.record(&item.meta, &item.provider, self.shell.refresh_minutes);
        }
        self.suppliers = items;
    }
    fn request_refresh(&mut self, cx: &mut Context<Self>) {
        if self.smoke || self.fixture { return; }
        if self.busy { self.refresh_queued = true; return; }
        if self.runtime.is_none() {
            self.runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .ok();
        }
        let Some(rt) = &self.runtime else {
            self.issue = Some("无法启动额度查询");
            cx.notify();
            return;
        };
        self.busy = true;
        self.next_refresh_at = None;
        self.issue = None;
        let extras = self.extras.clone();
        let interval = self.shell.refresh_minutes;
        let task = rt.spawn(async move {
            let client = providers::client().map_err(|_| "无法创建 HTTPS 客户端")?;
            let profile = profile();
            let approved = profile.as_ref().ok().cloned();
            Ok::<_, &'static str>(tokio::join!(
                providers::refresh(&client, profile.as_deref().map_err(|e| *e), interval),
                approved_sources(extras, approved)
            ))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await.unwrap_or(Err("额度查询已中止"));
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                if !this.initial_fit_done {
                    this.initial_fit_done = true;
                    this.auto_fit_pending = true;
                }
                match result {
                    Ok((snapshot, suppliers)) => {
                        this.apply_suppliers(suppliers);
                        this.snapshot = Arc::new(snapshot);
                        this.plots.clear();
                        this.rebuild_forecast(cx);
                    }
                    Err(e) => this.issue = Some(e),
                }
                this.update_tray_tooltip();
                if this.refresh_queued {
                    this.refresh_queued = false;
                    this.request_refresh(cx);
                } else {
                    this.next_refresh_at = Some(now().saturating_add(this.shell.refresh_minutes * 60_000));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn save_shell(&mut self) {
        if self.fixture { return; }
        self.shell.light = self.light;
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
        let _ = tray.set_tooltip(Some(summary));
    }
    fn dismiss_chart_hover(&mut self, cx: &mut Context<Self>) {
        if self.chart_hover.take().is_some() {
            cx.notify();
        }
    }

    fn start_shell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.observe_window_activation(window, |deck, window, cx| {
            if !window.is_window_active() {
                deck.dismiss_chart_hover(cx);
            }
        }).detach();
        let _ = windows_shell::topmost(window, self.shell.topmost);
        if self.shell.locked {
            let _ = windows_shell::set_resizable(window, false);
        }
        windows_shell::hide_frame_border(window);
        windows_shell::hide_from_taskbar(window);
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
                                    let _ = windows_shell::restore(window);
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
                                deck.request_refresh(cx);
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
            .justify_between()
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

    fn meter_calendar(&self, m: &Meter, days: Vec<chart_parity::DaySegment>, at: u64, expiries: &Value) -> Div {
        let ink = if self.light { rgb(0x142030) } else { rgb(0xe4e9f0) };
        let dim = if self.light { rgb(0x4d5965) } else { rgb(0xaab3bf) };
        let elapsed = match (m.reset_at, m.period_ms) {
            (Some(end), Some(period)) if period > 0 =>
                ((at.saturating_sub(end.saturating_sub(period))) as f64 / period as f64).clamp(0., 1.) as f32,
            _ => 0.,
        };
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
        if m.reset_at.zip(m.period_ms).is_some_and(|(end, period)| period > 0 && at >= end.saturating_sub(period) && at <= end) {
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
        if let (Some(end), Some(period)) = (m.reset_at, m.period_ms) {
            if let Some(start) = end.checked_sub(period) {
                for (index, (position, time)) in status_model::credit_markers(expiries, at, start, end).into_iter().enumerate() {
                    let label = format!("本周期内有重置券可用：{} 到期", chart_parity::local_reset_label(time).unwrap_or_default());
                    let id = format!("credit-marker-{}-{index}", m.id.as_deref().unwrap_or("window"));
                    bar_row = bar_row.child(div().id(SharedString::from(id)).absolute()
                        .left(relative(position)).ml(px(-5.)).top(px(0.))
                        .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
                        .child(Icon::default().data(CREDIT_MARKER_ICON).size(px(11.))));
                }
            }
        }
        let mut timeline = div().flex().flex_col().gap(px(2.)).child(bar_row);
        if has_days { timeline = timeline.child(labels); }
        if let Some(end) = m.reset_at {
            let countdown = status_model::reset_countdown(end, at);
            let label = chart_parity::local_reset_label(end).unwrap_or_default();
            timeline = timeline.child(div().flex().justify_between().text_size(px(10.))
                .text_color(dim).child(countdown).child(label));
        }
        timeline
    }

    fn chart(&self, m: &Meter, at: u64, previous: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let span = Span::for_meter(m, previous);
        let forecast = (self.show_balance_forecast && !previous)
            .then(|| chart_parity::balance_forecast(&self.snapshot, m, at, self.shell.refresh_minutes))
            .flatten();
        let dim = if self.light { rgb(0x4d5965) } else { rgb(0xaab3bf) };
        let data = model::balance_chart_in(&self.snapshot, m, span);
        let empty = data.runs.is_empty();
        let guide = if self.light { rgba(0x16854caa) } else { rgba(0x43d28aaf) };
        let key = chart_id("balance", m, previous);
        let caption = self.chart_hover.as_ref().filter(|hover| hover.id == key).and_then(|hover| hover.measured.clone()).unwrap_or_else(|| "0–100%".into());
        div().flex().flex_col().gap(px(2.))
            .child(div().flex().justify_between().text_size(px(11.)).text_color(dim)
                .child("余额").child(caption))
            .child(div().relative().child(self.plot_with_hover(key, "balance", m, span, data.runs, data.breaks, forecast,
                self.green(), self.muted().alpha(0.35), guide, 100., "%", self.shell.balance_height.pixels(),
                false, vec![], false, vec![], Vec::new(), cx))
                .when(empty, |el| el.child(div().absolute().left(px(4.)).top(px(8.))
                    .text_size(px(10.)).text_color(dim).child(if previous { "上周暂无记录" } else { "暂无连续有效采样" }))))
    }

    fn balance_plot(
        &self, series: Vec<Vec<(f32, f32)>>, forecast: Option<chart_parity::BalanceForecast>,
    ) -> impl IntoElement {
        let guide = if self.light { rgba(0x16854caa) } else { rgba(0x43d28aaf) };
        let fallback = series.first().and_then(|run| run.first()).filter(|point| point.1 < 1.).map(|_| (0., 1.));
        chart_view::balance_plot(Rc::new(series), Vec::new(), forecast, self.green(), self.muted().alpha(0.35), guide, px(self.shell.balance_height.pixels()), None, None, true, Vec::new(), false, fallback, self.shell.balance_backfill, Vec::new(), Vec::new())
    }
    fn plot_with_hover(
        &self, id: String, kind: &'static str, meter: &Meter, span: Option<Span>, series: Vec<Vec<(f32, f32)>>,
        breaks: Vec<model::PlotBreak>, forecast: Option<chart_parity::BalanceForecast>,
        tone: Rgba, axis: Rgba, guide: Rgba, value_scale: f64, unit: &'static str, height: f32, logarithmic: bool,
        daily_bars: Vec<(f32, f32, f32)>, daily_percentage: bool, daily_labels: Vec<(f32, f32, f32, String)>, projected: Vec<(f32, f32)>, cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let shared = Rc::new(series);
        let estimated_start = if kind == "balance" && !span.is_some_and(|span| span.previous) {
            shared.first().and_then(|run| run.first()).and_then(|&first| model::inferred_start(&self.snapshot, meter, first))
        } else { None };
        let now_marker = span.filter(|s| !s.previous).map(|s| (s.start, s.duration())).and_then(|(start, period)| {
            let at = now();
            let (sample_x, sample_y) = *shared.last()?.last()?;
            let sampled_at = start.saturating_add((sample_x as f64 * period as f64) as u64);
            let fresh = at >= sampled_at && at - sampled_at <= self.shell.refresh_minutes * 90_000;
            (fresh && at >= start && at <= start.saturating_add(period))
                .then_some((((at - start) as f64 / period as f64) as f32, sample_y))
        });
        let move_series = shared.clone();
        let bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
        let measured = bounds.clone();
        let move_id = id.clone();
        let exit_id = id.clone();
        let tooltip_projection = projected.clone();
        let tooltip_bars = daily_bars.clone();
        let tip = self.chart_hover.as_ref().filter(|hover| hover.id == id)
            .map(|hover| (hover.left, hover.tooltip.clone()));
        let light = self.light;
        div().id(SharedString::from(id)).relative()
            .on_prepaint(move |rect, _, _| measured.set(Some(rect)))
            .on_mouse_move(cx.listener(move |deck, event: &MouseMoveEvent, _, cx| {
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
                    let screen_y = |value: f32| {
                        let scaled = if logarithmic {
                            ((value as f64 * value_scale).max(0.).ln_1p() / value_scale.ln_1p()) as f32
                        } else { value };
                        height * (0.94 - 0.88 * scaled)
                    };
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
                            let result = chart_parity::balance_forecast_label(f, span.start, span.end)?;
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
                            Some((value, format!("{stamp} · 预测 {:.2}%/h", value as f64 * value_scale)))
                        });
                    let daily_tip = tooltip_bars.iter().enumerate().find_map(|(i, (left, right, top))| {
                        let top = if daily_percentage { height * (0.94 - 0.88 * top) } else { screen_y(*top) };
                        if x >= *left && x <= *right && y >= top && y <= height * 0.94 {
                            return daily_labels.get(i).map(|(_, _, _, label)| label.clone());
                        }
                        None
                    });
                    let tooltip = guide_tip
                        .or_else(|| projected_tip.as_ref().filter(|(value, _)| (y - screen_y(*value)).abs() <= 7.).map(|(_, tip)| tip.clone()))
                        .or(daily_tip)
                        .or_else(|| measured.clone())
                        .or_else(|| projected_tip.map(|(_, tip)| tip))
                        .unwrap_or_else(|| "该位置没有连续采样".into());
                    let tip_width = if tooltip.contains('\n') { 206. } else { 178. };
                    let left = (at_x - tip_width / 2.).clamp(0., (width - tip_width).max(0.)) as i32;
                    Some(ChartHover { id: move_id.clone(), measured, tooltip, left })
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
                logarithmic.then_some(value_scale), now_marker, kind == "balance", daily_bars, daily_percentage, estimated_start, self.shell.balance_backfill && !span.is_some_and(|s| s.previous), Self::history_boundaries(span, now()), projected))
            .when_some(tip, |el, (left, text)| el.child(
                div().absolute().top(px(if text.contains('\n') { -15. } else { 1. })).left(px(left as f32)).rounded(px(5.))
                    .px(px(5.)).py(px(2.)).text_size(px(10.))
                    .bg(if light { rgba(0xf6f7f9f5) } else { rgba(0x252a32f5) })
                    .text_color(if light { rgb(0x202630) } else { rgb(0xf0f2f7) })
                    .child(text)
            ))
    }
    fn rate_chart(&self, meter: &Meter, at: u64, supplier: Option<(&str, &[Value])>, previous: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let dim = if self.light { rgb(0x4d5965) } else { rgb(0xaab3bf) };
        let blue = if self.light { rgb(0x1564ad) } else { rgb(0x74b5ff) };
        let codex = supplier.is_none();
        let (provider_id, rows) = supplier.unwrap_or_else(|| {
            ("codex", self.snapshot["history"].as_array().map(Vec::as_slice).unwrap_or_default())
        });
        let span = Span::for_meter(meter, previous);
        let mode = if codex { self.shell.daily_usage_mode } else { DailyUsageMode::Off };
        let mut days = Vec::new();
        let mut series = span.map(|span| {
            let history = history_model::series_in(rows, meter, codex, span);
            let mut series = rate_model::chart_runs_smoothed(&history.runs, span, at, !codex && self.shell.show_recommended, self.shell.smooth_minutes);
            if mode != DailyUsageMode::Off {
                days = rate_model::daily_usage(&history.runs, span,
                    &chart_parity::day_segments(span.end, span.duration(), at));
                if mode == DailyUsageMode::Rate { series.include_daily_rates(&days); }
            }
            series
        });
        let mut projected = Vec::new();
        if codex && !previous && self.mode != Mode::Off &&
            meter.reset_at.is_some_and(|reset| at < reset)
        {
            if let (Some(series), Some(plot)) = (series.as_mut(), self.plots.iter().find(|plot|
                Some(plot.id.as_str()) == meter.id.as_deref() && Some(plot.reset_at) == meter.reset_at))
            {
                projected = series.with_projection(plot);
            }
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
        let empty = runs.is_empty() && projected.is_empty() && guide.is_none();
        let gold = if self.light { rgba(0x976219e0) } else { rgba(0xe5bd72dc) };
        let key = format!("{provider_id}:{}", chart_id("rate", meter, previous));
        let caption = self.chart_hover.as_ref().filter(|hover| hover.id == key).and_then(|hover| hover.measured.clone()).unwrap_or_else(|| format!("0–{maximum:.0}% / h"));
        div().flex().flex_col().gap(px(2.))
            .child(div().flex().justify_between().text_size(px(11.)).text_color(dim)
                .child(if percent { "消耗 · 日累计（%）" } else { "消耗" })
                .child(caption))
            .child(div().relative().child(self.plot_with_hover(key, "rate", meter, span, runs, Vec::new(), guide,
                blue, dim.alpha(0.35), gold, maximum, "% / h", self.shell.rate_height.pixels(),
                self.shell.rate_log_scale, bars, percent, labels, projected, cx))
                .when(empty, |el| el.child(div().absolute().left(px(4.)).top(px(8.))
                    .text_size(px(10.)).text_color(dim).child("需连续有效采样满 30 分钟"))))
    }

    fn previous_window(&self, meter: &Meter, at: u64, cx: &mut Context<Self>) -> impl IntoElement {
        let dim = self.muted();
        let span = Span::for_meter(meter, true);
        let mut block = div().flex().flex_col().gap(px(2.))
            .child(div().text_size(px(12.)).child(format!("{} · 上周", meter.label)));
        let Some(span) = span else {
            return block.child(div().text_size(px(10.)).text_color(dim).child("缺少当前窗口时间，无法定位上周"));
        };
        if self.chart { block = block.child(self.chart(meter, at, true, cx)); }
        if self.shell.rate_chart { block = block.child(self.rate_chart(meter, at, None, true, cx)); }
        if !self.chart && !self.shell.rate_chart {
            let rows = self.snapshot["history"].as_array().map(Vec::as_slice).unwrap_or_default();
            let history = history_model::series_in(rows, meter, true, span);
            let days = rate_model::daily_usage(&history.runs, span, &chart_parity::day_segments(span.end, span.duration(), at));
            let label = if days.is_empty() { "上周暂无连续有效采样".into() } else {
                format!("已记录消耗 {:.2}%", days.iter().map(|day| day.used).sum::<f64>())
            };
            block = block.child(div().text_size(px(10.)).text_color(dim).child(label));
        }
        let start = chart_parity::local_reset_label(span.start).unwrap_or_default();
        let end = chart_parity::local_reset_label(span.end).unwrap_or_default();
        block.child(div().flex().justify_between().bg(rgba(0x565b6555)).px(px(3.)).text_size(px(10.))
            .text_color(dim).child(start).child(end))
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
            .flex().items_center().justify_between().gap(px(5.)).cursor_pointer()
            .text_size(px(15.)).font_weight(FontWeight::SEMIBOLD)
            .child(div().flex().items_center().gap(px(6.)).child(title.to_owned())
                .when(!badge.is_empty(), |el| el.child(div().px(px(5.)).py(px(1.))
                    .rounded(px(10.)).border_1().border_color(self.track()).text_size(px(10.))
                    .text_color(self.muted()).child(badge.to_uppercase()))))
            .child(div().flex().gap(px(6.)).items_center().text_size(px(15.)).text_color(summary_color)
                .when(expiry_warning, |el| el.child(div().id("credit-expiry-warning").size(px(12.))
                    .rounded_full().bg(rgba(0x66aeff30)).flex().items_center().justify_center()
                    .tooltip(|window, cx| Tooltip::new("有重置券将在 24 小时内到期").build(window, cx))
                    .child(div().size(px(6.)).rounded_full().bg(rgb(0x66aeff)))))
                .child(summary).child(div().text_size(px(11.)).text_color(self.muted()).child(if collapsed { "▸" } else { "▾" })))
            .child(div().id(SharedString::from(format!("reorder-{id}")))
                    .absolute().right(px(0.)).top(px(-2.)).px(px(5.)).py(px(2.))
                    .rounded(px(5.)).bg(self.track()).cursor_move().text_color(self.muted())
                    .opacity(0.).group_hover("provider-header", |style| style.opacity(1.))
                    .tooltip(|window, cx| Tooltip::new("拖动调整顺序").build(window, cx))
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
            QuickAction::Interval(minutes) => self.set_refresh_interval(minutes),
            QuickAction::Settings => { self.open_settings(window, cx, false); return; }
            QuickAction::Hide => { let _ = windows_shell::hide(window); return; }
            QuickAction::Quit => { cx.quit(); return; }
            QuickAction::Provider(id) => windows_shell::toggle(&mut self.shell.hidden, &id),
            QuickAction::Balance => self.show_balance_forecast = !self.show_balance_forecast,
            QuickAction::Backfill => self.shell.balance_backfill = !self.shell.balance_backfill,
            QuickAction::Predict(mode) => self.change_mode(mode, cx),
            QuickAction::RateGuide => self.shell.show_recommended = !self.shell.show_recommended,
            QuickAction::DailyUsage(mode) => self.shell.daily_usage_mode = mode,
            QuickAction::LastWeek => {
                self.shell.show_last_week = !self.shell.show_last_week;
                self.rebuild_forecast(cx);
            }
            QuickAction::RateLog => self.shell.rate_log_scale = !self.shell.rate_log_scale,
            QuickAction::Footer => self.shell.footer_floating = !self.shell.footer_floating,
            QuickAction::BalanceSize(height) => {
                self.chart = height.is_some();
                if let Some(height) = height { self.shell.balance_height = height; }
            }
            QuickAction::RateSize(height) => {
                self.shell.rate_chart = height.is_some();
                if let Some(height) = height { self.shell.rate_height = height; }
                self.rebuild_forecast(cx);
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
        let pinned = self.shell.topmost;
        let extras = self.extras.clone();
        let fixture = self.fixture;
        let owner = cx.entity();
        // Finish the main-window event before constructing or reading the settings view.
        App::defer(cx, move |app| {
            let deck = owner.downgrade();
            let bounds = Bounds::centered(display_id, size(px(500.), px(620.)), app);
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
                    } else { profile().and_then(|path| extras.list(&path)) };
                    let (sources, status) = match sources {
                        Ok(sources) => (sources, String::new()),
                        Err(error) => (Vec::new(), error.to_owned()),
                    };
                    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().ok();
                    cx.new(|_| settings::SettingsPanel { deck, main, extras, key, sources, selected: None,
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
            .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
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
        let auto_fit = std::mem::take(&mut self.auto_fit_pending);
        let measured_footer = Rc::new(Cell::new(32.0_f32));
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
                assert!(windows_shell::restore(window));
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
                if self.shell.show_last_week {
                    cd = cd.child(self.previous_window(&m, at, cx));
                    continue;
                }
                let days = match (m.reset_at, m.period_ms) {
                    (Some(end), Some(period)) if period == 5 * 3_600_000 =>
                        chart_parity::hour_segments(end, period, at),
                    (Some(end), Some(period)) if self.shell.codex_daily && period == 7 * 24 * 3_600_000 =>
                        chart_parity::day_segments(end, period, at),
                    _ => Vec::new(),
                };
                cd = cd.child(self.meter_heading(&m, !days.is_empty()));
                if self.chart {
                    cd = cd.child(self.chart(&m, at, false, cx));
                }
                if self.shell.rate_chart {
                    cd = cd.child(self.rate_chart(&m, at, None, false, cx));
                }
                cd = cd.child(self.meter_calendar(&m, days, at, &codex["data"]["creditExpiries"]));
            }
            if let Some(n) = codex["data"]["credits"].as_f64() {
                let label = if n > 0. {
                    status_model::credit_expiry_label(&codex["data"]["creditExpiries"], at)
                } else { "重置券".into() };
                let details = status_model::credit_details(&codex["data"]["creditExpiries"],
                    n.max(0.) as usize, chart_parity::local_date_label);
                cd = cd.child(div().id("codex-credits").flex().justify_between().gap(px(8.))
                    .child(label).child(div().id("codex-credit-details").when(n > 0., |el| el.underline()
                        .tooltip(move |window, cx| Tooltip::new(details.clone()).build(window, cx)))
                        .child(format!("共 {n} 张可用"))));
            }
            if let Some(n) = self.snapshot["historyNotice"].as_str() {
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
                    if self.chart && item.meta["display"]["balance"] == true {
                        if let Some(history) = item.meta["id"]
                            .as_str()
                            .and_then(|id| self.extra_history.get(id))
                        {
                            let runs = model::balance_history(history, &m);
                            if !runs.is_empty() {
                                card = card.child(self.balance_plot(runs, None));
                            }
                        }
                    }
                    if self.shell.rate_chart && item.meta["display"]["rate"] == true {
                        if let Some(history) = item.meta["id"].as_str().and_then(|id| self.extra_history.get(id)) {
                            card = card.child(self.rate_chart(&m, now(), Some((id, history)), false, cx));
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
                Some(next) => format!("{updated} · {}", status_model::refresh_countdown(next, now())),
                None => updated,
            }
        };
        let footer_height = measured_footer.clone();
        let footer_floating = self.shell.footer_floating;
        let footer = div()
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
            .on_prepaint(move |bounds, _, _| footer_height.set(bounds.size.height.as_f32()))
            ;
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
        let footer_height = measured_footer.clone();
        let measured_container = self.reorder_container.clone();
        let card_content = card_content.on_prepaint(move |bounds, window, _| {
            measured_container.set(Some(bounds));
            if !auto_fit { return; }
            let content_height = bounds.size.height.as_f32();
            window.on_next_frame(move |window, cx| {
                let footer = footer_height.get();
                // The floating scroll container reserves 70 px below its viewport;
                // include that reservation as well as its vertical padding so the
                // last card is not clipped after expanding from a short window.
                let desired = content_height + (footer + 44.).max(84.);
                let max_height = window.display(cx).map(|display| display.visible_bounds().size.height.as_f32() * 0.75)
                    .unwrap_or(720.);
                let min_height = (footer + 100.).min(max_height);
                let height = desired.clamp(min_height, max_height);
                window.resize(size(window.viewport_size().width, px(height)));
            });
        });
        let cards = div().id("quota-deck-scroll").flex().flex_col().min_h(px(0.))
            .when(!footer_floating, |el| el.flex_1())
            .when(footer_floating, |el| el.flex_none().max_h((window.viewport_size().height - px(70.)).max(px(0.))))
            .overflow_y_scroll().px(px(10.)).py(px(7.)).child(card_content);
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
        let show_last_week = self.shell.show_last_week;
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
            .gap(px(6.))
            .p(px(10.))
            .text_size(px(15.))
            .text_color(self.ink())
            .relative()
            .when(!locked, |root| root.border_2().border_dashed().border_color(gpui_kit::transparent_black())
                .hover(|style| style.border_color(rgba(0x758496c0)))
                .children([(true, true), (true, false), (false, true), (false, false)].into_iter().map(|(top, left)| {
                    div().absolute().size(px(8.)).bg(rgba(0x758496dd)).border_1().border_color(rgba(0xffffff99)).invisible()
                        .group_hover("widget-resize", |style| style.visible())
                        .when(top, |el| el.top(px(0.))).when(!top, |el| el.bottom(px(0.)))
                        .when(left, |el| el.left(px(0.))).when(!left, |el| el.right(px(0.)))
                })))
            .child(cards)
            .child(footer)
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
                        move |menu, _, _| menu.item(menu_item(deck.clone(), QuickAction::Dates, "按天显示".into(), daily, true))
                            .item(menu_item(deck.clone(), QuickAction::LastWeek, "显示上周用量".into(), show_last_week, true))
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
                window_background: WindowBackgroundAppearance::Transparent,
                window_min_size: Some(size(px(342.), px(140.))),
                ..Default::default()
            },
            move |window, cx| {
                cx.new(|cx| {
                    let shell = if smoke || fixture {
                        windows_shell::Preferences::default()
                    } else {
                        windows_shell::Preferences::load()
                    };
                    apply_theme(shell.light, cx);
                    let mode = if smoke || fixture { Mode::default() } else {
                        settings_path().as_deref().and_then(read_mode)
                            .or_else(|| profile().ok().and_then(|p| read_mode(&p.join("layout.json"))))
                            .unwrap_or_else(|| if shell.show_recommended { Mode::default() } else { Mode::Off })
                    };
                    let focus = cx.focus_handle();
                    focus.focus(window, cx);
                    let mut view = Deck {
                        focus,
                        snapshot: Arc::new(model::startup_snapshot(smoke || fixture, now())),
                        mode,
                        forecast_revision: 0,
                        plots: Vec::new(),
                        runtime: None,
                        shell: shell.clone(),
                        tray: None,
                        extras: Arc::new(ExtraService::default()),
                        suppliers: vec![],
                        extra_history: Default::default(),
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
                        next_refresh_at: None,
                        auto_fit_pending: smoke || fixture,
                        initial_fit_done: smoke || fixture,
                        light: shell.light,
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
                    view.start_shell(window, cx);
                    if fixture { view.rebuild_forecast(cx); }
                    if !smoke { view.start_forecast_clock(cx); }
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
