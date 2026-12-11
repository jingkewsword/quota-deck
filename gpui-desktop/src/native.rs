use crate::{
    chart_parity,
    chart_view,
    interaction_model::WindowGesture,
    model::{self, Meter},
    rate_model,
    status_model,
    windows_shell::{self, CardOpacity, ChartHeight, DailyUsageMode, TrayAction},
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::{Icon, menu::{ContextMenuExt, PopupMenuItem}, theme::{Theme, ThemeMode}, tooltip::Tooltip};
use quota_deck_rust::{extra_service::ExtraService, providers};
use serde_json::Value;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

actions!(quota_deck, [LockWidget]);

#[derive(Clone)]
enum QuickAction {
    Refresh, Interval(u64), Provider(String), Balance, Backfill, RateGuide, RateLog, Footer, DailyUsage(DailyUsageMode),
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

struct Deck {
    focus: FocusHandle,
    snapshot: Value,
    runtime: Option<tokio::runtime::Runtime>,
    shell: windows_shell::Preferences,
    tray: Option<tray_icon::TrayIcon>,
    extras: Arc<ExtraService>,
    suppliers: Vec<Supplier>,
    extra_history: HashMap<String, Vec<Value>>,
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
    chart_hover: Option<(String, String)>,
    next_refresh_at: Option<u64>,
    auto_fit_pending: bool,
    initial_fit_done: bool,
    light: bool,
    chart: bool,
    show_balance_forecast: bool,
    settings_window: Option<WindowHandle<SettingsPanel>>,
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
                        "授权需要重新核对，请在 Rust 参考界面处理"
                    } else {
                        "尚未授权，请在 Rust 参考界面配置"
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
impl Deck {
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
        self.extra_history.retain(|id, _| {
            items.iter().any(|p| {
                p.meta["id"] == id.as_str()
                    && p.provider["data"].is_object()
                    && self.suppliers.iter().any(|old| {
                        old.meta["id"] == id.as_str() && old.meta["revision"] == p.meta["revision"]
                    })
            })
        });
        for item in &items {
            if item.meta["display"]["balance"] != true {
                continue;
            }
            let (Some(id), Some(t), Some(windows)) = (
                item.meta["id"].as_str(),
                item.provider["dataAt"].as_u64(),
                item.provider["data"]["windows"].as_array(),
            ) else {
                continue;
            };
            let history = self.extra_history.entry(id.to_owned()).or_default();
            history.push(serde_json::json!({"timestampMs":t,"sampleIntervalMs":self.shell.refresh_minutes * 60_000,"data":{"windows":windows}}));
            if history.len() > 2016 {
                history.remove(0);
            }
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
                        this.snapshot = snapshot;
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
    fn start_shell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    fn chart(&self, m: &Meter, at: u64, cx: &mut Context<Self>) -> impl IntoElement {
        let forecast = self.show_balance_forecast
            .then(|| chart_parity::balance_forecast(&self.snapshot, m, at, self.shell.refresh_minutes))
            .flatten();
        let dim = if self.light { rgb(0x4d5965) } else { rgb(0xaab3bf) };
        let data = model::balance_chart(&self.snapshot, m);
        let empty = data.runs.is_empty();
        let guide = if self.light { rgba(0x16854caa) } else { rgba(0x43d28aaf) };
        let key = format!("balance-plot-{}", m.id.as_deref().unwrap_or("window"));
        let caption = self.chart_hover.as_ref().filter(|(id, _)| id == &key).map(|(_, text)| text.clone()).unwrap_or_else(|| "0–100%".into());
        div().flex().flex_col().gap(px(2.))
            .child(div().flex().justify_between().text_size(px(11.)).text_color(dim)
                .child("余额").child(caption))
            .child(div().relative().child(self.plot_with_hover("balance", m, data.runs, data.breaks, forecast,
                self.green(), self.muted().alpha(0.35), guide, 100., "%", self.shell.balance_height.pixels(), false, Vec::new(), false, Vec::new(), cx))
                .when(empty, |el| el.child(div().absolute().left(px(4.)).top(px(8.))
                    .text_size(px(10.)).text_color(dim).child("暂无连续有效采样"))))
    }

    fn balance_plot(
        &self, series: Vec<Vec<(f32, f32)>>, forecast: Option<chart_parity::BalanceForecast>,
    ) -> impl IntoElement {
        let guide = if self.light { rgba(0x16854caa) } else { rgba(0x43d28aaf) };
        let fallback = series.first().and_then(|run| run.first()).filter(|point| point.1 < 1.).map(|_| (0., 1.));
        chart_view::balance_plot(Rc::new(series), Vec::new(), forecast, self.green(), self.muted().alpha(0.35), guide, px(self.shell.balance_height.pixels()), None, None, true, Vec::new(), false, fallback, self.shell.balance_backfill)
    }
    fn plot_with_hover(
        &self, kind: &'static str, meter: &Meter, series: Vec<Vec<(f32, f32)>>,
        breaks: Vec<model::PlotBreak>, forecast: Option<chart_parity::BalanceForecast>,
        tone: Rgba, axis: Rgba, guide: Rgba, value_scale: f64, unit: &'static str, height: f32, logarithmic: bool,
        daily_bars: Vec<(f32, f32, f32)>, daily_percentage: bool, daily_labels: Vec<(f32, f32, String)>, cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let id = format!("{kind}-plot-{}", meter.id.as_deref().unwrap_or("window"));
        let start = meter.reset_at.zip(meter.period_ms).and_then(|(end, period)| end.checked_sub(period));
        let period = meter.period_ms;
        let shared = Rc::new(series);
        let estimated_start = if kind == "balance" {
            shared.first().and_then(|run| run.first()).and_then(|&first| model::inferred_start(&self.snapshot, meter, first))
        } else { None };
        let now_marker = start.zip(period).and_then(|(start, period)| {
            let at = now();
            let (sample_x, sample_y) = *shared.last()?.last()?;
            let sampled_at = start.saturating_add((sample_x as f64 * period as f64) as u64);
            let fresh = at >= sampled_at && at - sampled_at <= self.shell.refresh_minutes * 90_000;
            (fresh && at >= start && at <= start.saturating_add(period))
                .then_some((((at - start) as f64 / period as f64) as f32, sample_y))
        });
        let hover_series = shared.clone();
        let move_series = shared.clone();
        let bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
        let measured = bounds.clone();
        let tooltip_bounds = bounds.clone();
        let move_bounds = bounds.clone();
        let move_id = id.clone();
        let exit_id = id.clone();
        let tooltip_guide = forecast;
        let tooltip_bars = daily_bars.clone();
        div().id(SharedString::from(id)).relative()
            .on_prepaint(move |rect, _, _| measured.set(Some(rect)))
            .on_mouse_move(cx.listener(move |deck, event: &MouseMoveEvent, _, cx| {
                let caption = move_bounds.get().and_then(|rect| {
                    let width = rect.size.width.as_f32();
                    if width <= 0. { return None; }
                    let x = (event.position.x - rect.left()).as_f32() / width;
                    let (sample_x, sample_y) = chart_parity::nearest_in_runs(&move_series, x, 2. / width)?;
                    let time = start?.saturating_add((sample_x as f64 * period? as f64) as u64);
                    Some(format!("{} · {:.2}{unit}", chart_parity::local_reset_label(time)?, sample_y as f64 * value_scale))
                });
                let next = caption.map(|text| (move_id.clone(), text));
                if deck.chart_hover != next { deck.chart_hover = next; cx.notify(); }
            }))
            .on_mouse_exit(cx.listener(move |deck, _: &MouseExitEvent, _, cx| {
                if deck.chart_hover.as_ref().is_some_and(|(id, _)| id == &exit_id) { deck.chart_hover = None; cx.notify(); }
            }))
            .tooltip(move |window, cx| {
                let text = tooltip_bounds.get().and_then(|rect| {
                    let width = rect.size.width.as_f32();
                    let height = rect.size.height.as_f32();
                    if width <= 0. || height <= 0. { return None; }
                    let x = (window.mouse_position().x - rect.left()).as_f32() / width;
                    let y = (window.mouse_position().y - rect.top()).as_f32();
                    if let Some(guide) = tooltip_guide {
                        let guide_y = if logarithmic { ((guide.from.1 as f64 * value_scale).max(0.).ln_1p() / value_scale.ln_1p()) as f32 } else { guide.from.1 };
                        let screen_y = height * (0.94 - 0.88 * guide_y);
                        if kind == "rate" && x >= guide.from.0 && x <= guide.to.0 && (y - screen_y).abs() <= 7. {
                            return Some(format!("推荐速率 {:.2} % / 天（均摊）", guide.from.1 as f64 * value_scale * 24.));
                        }
                    }
                    for (i, (left, right, top)) in tooltip_bars.iter().enumerate() {
                        let normalized = if logarithmic && !daily_percentage { ((*top as f64 * value_scale).max(0.).ln_1p() / value_scale.ln_1p()) as f32 } else { *top };
                        if x >= *left && x <= *right && y >= height * (0.94 - 0.88 * normalized) && y <= height * 0.94 {
                            if let Some((_, _, label)) = daily_labels.get(i) { return Some(label.clone()); }
                        }
                    }
                    let (sample_x, sample_y) = chart_parity::nearest_in_runs(&hover_series, x, 2. / width)?;
                    let time = start?.saturating_add((sample_x as f64 * period? as f64) as u64);
                    let label = chart_parity::local_reset_label(time)?;
                    Some(format!("{label} · {:.2}{unit}", sample_y as f64 * value_scale))
                }).unwrap_or_else(|| "该位置没有连续采样".into());
                Tooltip::new(text).build(window, cx)
            })
            .child(chart_view::balance_plot(shared, breaks, forecast, tone, axis, guide, px(height),
                logarithmic.then_some(value_scale), now_marker, kind == "balance", daily_bars, daily_percentage, estimated_start, self.shell.balance_backfill))
    }
    fn rate_chart(&self, meter: &Meter, at: u64, rows: Option<&[Value]>, cx: &mut Context<Self>) -> impl IntoElement {
        let dim = if self.light { rgb(0x4d5965) } else { rgb(0xaab3bf) };
        let blue = if self.light { rgb(0x1564ad) } else { rgb(0x74b5ff) };
        let mut series = match rows {
            Some(rows) => rate_model::chart_rows(rows, meter, at, self.shell.show_recommended, false),
            None => rate_model::chart(&self.snapshot, meter, at, self.shell.show_recommended),
        };
        let daily = if rows.is_none() && self.shell.daily_usage_mode != DailyUsageMode::Off {
            self.snapshot["history"].as_array().map(|rows| rate_model::daily_usage(rows, meter, at)).unwrap_or_default()
        } else { Vec::new() };
        if self.shell.daily_usage_mode == DailyUsageMode::Rate {
            if let Some(series) = &mut series {
                let next_max = daily.iter().fold(series.max_per_hour, |max, day| max.max(day.rate.ceil()));
                let ratio = (series.max_per_hour / next_max) as f32;
                for run in &mut series.runs { for point in run { point.1 *= ratio; } }
                if let Some((_, y)) = &mut series.recommendation { *y *= ratio; }
                series.max_per_hour = next_max;
            }
        }
        let maximum = series.as_ref().map_or(1., |s| s.max_per_hour);
        let daily_percentage = self.shell.daily_usage_mode == DailyUsageMode::Percent;
        let ceiling = if daily_percentage { daily.iter().fold(100.0_f64, |max, day| max.max(day.used.ceil())) } else { maximum };
        let labels = daily.iter().map(|day| {
            let time = meter.reset_at.zip(meter.period_ms).map(|(end, period)| end.saturating_sub(period).saturating_add((day.start as f64 * period as f64) as u64));
            let date = time.and_then(chart_parity::local_reset_label).unwrap_or_default();
            let extra = if daily_percentage { String::new() } else { format!(" · 日均速率 {:.2} % / h", day.rate) };
            (day.start, day.observed_end, format!("{} 已记录消耗 {:.2}%{}", date, day.used, extra))
        }).collect();
        let bars = daily.into_iter().map(|day| (day.start, day.observed_end,
            (if daily_percentage { day.used } else { day.rate } / ceiling).clamp(0., 1.) as f32)).collect();
        let (runs, guide) = match series {
            Some(series) => {
                let guide = series.recommendation.map(|(x, y)| chart_parity::BalanceForecast {
                    from: (x, y), to: (1., y), depleted: false,
                });
                (series.runs, guide)
            }
            None => (Vec::new(), None),
        };
        let empty = runs.is_empty();
        let key = format!("rate-plot-{}", meter.id.as_deref().unwrap_or("window"));
        let caption = self.chart_hover.as_ref().filter(|(id, _)| id == &key).map(|(_, text)| text.clone()).unwrap_or_else(|| format!("0–{maximum:.0}% / h"));
        div().flex().flex_col().gap(px(2.))
            .child(div().flex().justify_between().text_size(px(11.)).text_color(dim)
                .child("消耗").child(caption))
            .child(div().relative().child(self.plot_with_hover("rate", meter, runs, Vec::new(), guide,
                blue, dim.alpha(0.35), rgba(0xe5bd7273), maximum, "% / h", self.shell.rate_height.pixels(), self.shell.rate_log_scale, bars, daily_percentage, labels, cx))
                .when(empty, |el| el.child(div().absolute().left(px(4.)).top(px(8.))
                    .text_size(px(10.)).text_color(dim).child("需连续有效采样满 30 分钟"))))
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
            QuickAction::RateGuide => self.shell.show_recommended = !self.shell.show_recommended,
            QuickAction::RateLog => self.shell.rate_log_scale = !self.shell.rate_log_scale,
            QuickAction::Footer => self.shell.footer_floating = !self.shell.footer_floating,
            QuickAction::DailyUsage(mode) => self.shell.daily_usage_mode = mode,
            QuickAction::BalanceSize(height) => {
                self.chart = height.is_some();
                if let Some(height) = height { self.shell.balance_height = height; }
            }
            QuickAction::RateSize(height) => {
                self.shell.rate_chart = height.is_some();
                if let Some(height) = height { self.shell.rate_height = height; }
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
        let owner = cx.entity();
        // Finish the main-window event before constructing or reading the settings view.
        App::defer(cx, move |app| {
            let deck = owner.downgrade();
            let bounds = Bounds::centered(display_id, size(px(440.), px(365.)), app);
            let opening = app.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    display_id,
                    window_min_size: Some(size(px(350.), px(285.))),
                    ..Default::default()
                },
                move |window, cx| {
                    window.set_window_title("Quota Deck 设置");
                    // Keep settings above the pinned widget without changing its pin preference.
                    if pinned { let _ = windows_shell::topmost(window, true); }
                    cx.new(|_| SettingsPanel { deck, main })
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
            .py(px(3.))
            .rounded(px(6.))
            .border_1()
            .border_color(if selected { self.green() } else { self.track() })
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
    fn setting_row(&self, label: &'static str, values: Div) -> Div {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(6.))
            .child(div().text_color(self.muted()).child(label))
            .child(values.flex().flex_wrap().gap(px(4.)))
    }
    fn settings(&self, main: AnyWindowHandle, cx: &mut Context<Self>) -> Div {
        let theme = div().children(
            [("theme-dark", "深色", false), ("theme-light", "浅色", true)]
                .into_iter()
                .map(|(id, label, light)| {
                    self.setting_button(id, label, self.light == light)
                        .on_click(cx.listener(move |s, _, settings, cx| {
                            s.light = light;
                            apply_theme(light, cx);
                            s.save_shell();
                            settings.refresh();
                            cx.notify();
                        }))
                }),
        );
        let opacity = div().children(
            [("opacity-faint", "40%", CardOpacity::Faint), ("opacity-light", "60%", CardOpacity::Light),
             ("opacity-medium", "82%", CardOpacity::Medium), ("opacity-high", "90%", CardOpacity::High),
             ("opacity-solid", "100%", CardOpacity::Solid)]
                .into_iter()
                .map(|(id, label, opacity)| {
                    self.setting_button(id, label, self.shell.card_opacity == opacity)
                        .on_click(cx.listener(move |s, _, settings, cx| {
                            s.shell.card_opacity = opacity;
                            s.save_shell();
                            settings.refresh();
                            cx.notify();
                        }))
                }),
        );
        let interval = div().children(
            [("interval-1", "1 分钟", 1), ("interval-5", "5 分钟", 5),
             ("interval-10", "10 分钟", 10), ("interval-30", "30 分钟", 30)]
                .into_iter().map(|(id, label, minutes)| {
                    self.setting_button(id, label, self.shell.refresh_minutes == minutes)
                        .on_click(cx.listener(move |deck, _, settings, cx| {
                            deck.set_refresh_interval(minutes);
                            deck.save_shell(); settings.refresh(); cx.notify();
                        }))
                }),
        );
        let sizes = [("关闭", None), ("低", Some(ChartHeight::Low)),
            ("中", Some(ChartHeight::Medium)), ("高", Some(ChartHeight::High))];
        let charts = div().children(sizes.into_iter().enumerate().map(|(index, (label, height))| {
            let selected = height.map_or(!self.chart, |h| self.chart && self.shell.balance_height == h);
            self.setting_button(SharedString::from(format!("balance-size-{index}")), label, selected)
                .on_click(cx.listener(move |s, _, settings, cx| {
                    s.chart = height.is_some();
                    if let Some(height) = height { s.shell.balance_height = height; }
                    s.save_shell(); settings.refresh(); cx.notify();
                }))
        }));
        let balance = div().child(
            self.setting_button(
                "balance-forecast",
                if self.show_balance_forecast { "显示" } else { "隐藏" },
                self.show_balance_forecast,
            )
            .on_click(cx.listener(|s, _, settings, cx| {
                s.show_balance_forecast = !s.show_balance_forecast;
                s.save_shell();
                settings.refresh();
                cx.notify();
            })),
        );
        let backfill = div().child(self.setting_button("balance-backfill", if self.shell.balance_backfill { "显示" } else { "隐藏" }, self.shell.balance_backfill)
            .on_click(cx.listener(|s, _, settings, cx| {
                s.shell.balance_backfill = !s.shell.balance_backfill;
                s.save_shell(); settings.refresh(); cx.notify();
            })));
        let consumption = div().children(sizes.into_iter().enumerate().map(|(index, (label, height))| {
            let selected = height.map_or(!self.shell.rate_chart, |h| self.shell.rate_chart && self.shell.rate_height == h);
            self.setting_button(SharedString::from(format!("rate-size-{index}")), label, selected)
                .on_click(cx.listener(move |s, _, settings, cx| {
                    s.shell.rate_chart = height.is_some();
                    if let Some(height) = height { s.shell.rate_height = height; }
                    s.save_shell(); settings.refresh(); cx.notify();
                }))
        }));
        let rate_guide = div().child(self.setting_button("rate-guide", "推荐线", self.shell.show_recommended)
                .on_click(cx.listener(|s, _, settings, cx| {
                    s.shell.show_recommended = !s.shell.show_recommended;
                    s.save_shell(); settings.refresh(); cx.notify();
                })));
        let desktop = div()
            .child(
                self.setting_button("pin", if self.shell.topmost { "已置顶" } else { "置顶" }, self.shell.topmost)
                    .on_click(cx.listener(move |deck, _, settings, cx| {
                        let next = !deck.shell.topmost;
                        if main.update(cx, |_, window, _| windows_shell::topmost(window, next)).unwrap_or(false) {
                            deck.shell.topmost = next;
                            let _ = windows_shell::topmost(settings, next);
                            deck.save_shell();
                        } else {
                            deck.issue = Some("无法切换置顶");
                        }
                        settings.refresh();
                        cx.notify();
                    })),
            )
            .child(
                self.setting_button("hide", if self.tray.is_some() { "收起到托盘" } else { "退出" }, false)
                    .on_click(cx.listener(move |deck, _, settings, cx| {
                        if deck.tray.is_none() {
                            cx.quit();
                        } else if main.update(cx, |_, window, _| windows_shell::hide(window)).unwrap_or(false) {
                            settings.remove_window();
                        } else {
                            deck.issue = Some("无法收起主挂件");
                            cx.notify();
                        }
                    })),
            );
        let footer_mode = div().children([(true, "悬浮"), (false, "固定底部")].into_iter().map(|(floating, label)| {
            self.setting_button(if floating { "footer-floating" } else { "footer-pinned" }, label, self.shell.footer_floating == floating)
                .on_click(cx.listener(move |s, _, settings, cx| {
                    s.shell.footer_floating = floating; s.save_shell(); settings.refresh(); cx.notify();
                }))
        }));
        self.card("额度与外观")
            .child(self.setting_row("主题", theme))
            .child(self.setting_row("卡片不透明度", opacity))
            .child(self.setting_row("刷新间隔", interval))
            .child(self.setting_row("余额趋势图", charts))
            .child(self.setting_row("余额预测线", balance))
            .child(self.setting_row("回溯到 100%", backfill))
            .child(self.setting_row("消耗速率", consumption))
            .child(self.setting_row("消耗推荐线", rate_guide))
            .child(self.setting_row("窗口", desktop))
            .child(self.setting_row("状态栏", footer_mode))
    }
}
struct SettingsPanel {
    deck: WeakEntity<Deck>,
    main: AnyWindowHandle,
}
impl Render for SettingsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let main = self.main;
        let Some(deck) = self.deck.upgrade() else {
            return div().id("quota-deck-settings").child("Quota Deck 未运行");
        };
        let (card, bg, ink, accent) = deck.update(cx, |deck, cx| {
            (deck.settings(main, cx),
             if deck.light { rgb(0xeef2f7) } else { rgb(0x181b22) },
             deck.ink(), deck.green())
        });
        div().id("quota-deck-settings").size_full().overflow_y_scroll()
            .flex().flex_col().gap(px(12.)).p(px(16.)).bg(bg).text_color(ink)
            .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD)
                .child("Quota Deck"))
            .child(div().flex().gap(px(4.)).children((0..3).map(|n| {
                div().h(px(3.)).w(px(18. - 4. * n as f32)).rounded(px(2.)).bg(accent)
            })))
            .child(card)
    }
}

impl Render for Deck {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                let days = match (m.reset_at, m.period_ms) {
                    (Some(end), Some(period)) if period == 5 * 3_600_000 =>
                        chart_parity::hour_segments(end, period, at),
                    (Some(end), Some(period)) if self.shell.codex_daily && period == 7 * 24 * 3_600_000 =>
                        chart_parity::day_segments(end, period, at),
                    _ => Vec::new(),
                };
                cd = cd.child(self.meter_heading(&m, !days.is_empty()));
                if self.chart {
                    cd = cd.child(self.chart(&m, at, cx));
                }
                if self.shell.rate_chart {
                    cd = cd.child(self.rate_chart(&m, at, None, cx));
                }
                cd = cd.child(self.meter_calendar(&m, days, at, &codex["data"]["creditExpiries"]));
            }
            if let Some(n) = codex["data"]["credits"].as_f64() {
                let label = if n > 0. {
                    status_model::credit_expiry_label(&codex["data"]["creditExpiries"], at)
                } else { "暂无重置".into() };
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
                            card = card.child(self.rate_chart(&m, now(), Some(history), cx));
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
        let chart = self.chart;
        let balance = self.show_balance_forecast;
        let backfill = self.shell.balance_backfill;
        let balance_height = self.shell.balance_height;
        let rate_height = self.shell.rate_height;
        let rate_chart = self.shell.rate_chart;
        let rate_guide = self.shell.show_recommended;
        let rate_log = self.shell.rate_log_scale;
        let daily_usage = self.shell.daily_usage_mode;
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
                    .submenu("显示供应商", window, cx, move |mut menu, _, _| {
                        for (id, name) in &providers {
                            let shown = !hidden.contains(id);
                            menu = menu.item(menu_item(deck.clone(), QuickAction::Provider(id.clone()), name.clone(), shown, !shown || visible > 1));
                        }
                        menu
                    })
                    .submenu("Codex", window, cx, {
                        let deck = menu_deck.clone();
                        move |menu, _, _| menu.item(menu_item(deck.clone(), QuickAction::Dates, "按天显示".into(), daily, true))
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
                            menu.separator().item(menu_item(deck.clone(), QuickAction::RateGuide, "显示推荐速率线".into(), rate_guide, true))
                                .submenu("每日消耗量", window, cx, move |mut menu, _, _| {
                                    for (label, mode) in [("关闭", DailyUsageMode::Off), ("开启（%）", DailyUsageMode::Percent), ("开启（% / h）", DailyUsageMode::Rate)] {
                                        menu = menu.item(menu_item(daily_deck.clone(), QuickAction::DailyUsage(mode), label.into(), daily_usage == mode, true));
                                    }
                                    menu
                                })
                                .item(menu_item(deck.clone(), QuickAction::RateLog, "对数坐标".into(), rate_log, true))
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
                    let focus = cx.focus_handle();
                    focus.focus(window, cx);
                    let mut view = Deck {
                        focus,
                        snapshot: model::startup_snapshot(smoke || fixture, now()),
                        runtime: None,
                        shell: shell.clone(),
                        tray: None,
                        extras: Arc::new(ExtraService::default()),
                        suppliers: vec![],
                        extra_history: HashMap::new(),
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
