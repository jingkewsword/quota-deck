use crate::{
    chart_parity,
    chart_view::{self, ChartDecor},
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
use quota_deck_rust::{extra_service::ExtraService, providers};
use serde_json::Value;
use std::{
    cell::Cell,
    collections::HashMap,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

actions!(quota_deck, [LockWidget]);

#[derive(Clone)]
enum QuickAction {
    Refresh, Interval(u64), Provider(String), Balance, RateGuide,
    DailyUsage(DailyUsageMode), LastWeek,
    BalanceSize(Option<ChartHeight>), RateSize(Option<ChartHeight>), Dates, Settings, Pin, Lock, Hide, Quit,
    
}

const LOCK_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="5" y="11" width="14" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4M12 15v2"/></svg>"#;
const UNLOCK_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="5" y="11" width="14" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 7.9-1M12 15v2"/></svg>"#;
const REFRESH_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6v4h-4M4 18v-4h4M4.9 9a7.5 7.5 0 0 1 12.4-2.2L20 10M4 14l2.7 3.2A7.5 7.5 0 0 0 19.1 15"/></svg>"#;
const CREDIT_MARKER_ICON: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 12"><path fill="currentColor" stroke="#111215" stroke-width="1.5" stroke-linejoin="round" d="M6 1.4 10.6 6 6 10.6 1.4 6Z"/></svg>"##;
const SETTINGS_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8Z"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06-1.9 3.29-.08-.02a1.65 1.65 0 0 0-1.74.62l-.05.07h-3.8l-.03-.08a1.65 1.65 0 0 0-1.52-1.03 1.65 1.65 0 0 0-1.52 1.03l-.03.08h-3.8l-.05-.07a1.65 1.65 0 0 0-1.74-.62l-.08.02-1.9-3.29.06-.06A1.65 1.65 0 0 0 1.9 15l-.08-.03v-3.8l.08-.03a1.65 1.65 0 0 0 1.03-1.52c0-.44-.17-.86-.47-1.17L2.4 8.4l1.9-3.29.08.02a1.65 1.65 0 0 0 1.74-.62l.05-.07h3.8l.03.08a1.65 1.65 0 0 0 3.04 0l.03-.08h3.8l.05.07a1.65 1.65 0 0 0 1.74.62l.08-.02 1.9 3.29-.06.06a1.65 1.65 0 0 0 .33 1.82l.08.03v3.8Z"/></svg>"#;

fn menu_item(deck: Entity<Deck>, action: QuickAction, label: String, checked: bool, enabled: bool) -> PopupMenuItem {
    PopupMenuItem::new(label).checked(checked).disabled(!enabled).on_click(move |_, window, cx| {
        deck.update(cx, |deck, cx| deck.apply_quick_action(action.clone(), window, cx));
    })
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

#[derive(Clone)]
struct ProviderDrag { id: String, title: String }

impl Render for ProviderDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().px(px(10.)).py(px(5.)).rounded(px(6.))
            .bg(rgba(0x17191ee8)).text_color(rgb(0xf4f4f5)).child(self.title.clone())
    }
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
fn history_boundaries(span: Option<Span>, now: u64) -> Vec<f32> {
    span.filter(|span| span.previous).map(|span|
        chart_parity::day_segments(span.end, span.duration(), now).into_iter().map(|day| day.start).collect()
    ).unwrap_or_default()
}

impl Deck {
    fn reorder_providers(&mut self, dragged: &str, target: &str, known: &[String]) {
        if dragged == target { return; }
        let mut order = self.shell.order.clone();
        for id in known {
            if !order.contains(id) { order.push(id.clone()); }
        }
        let Some(source) = order.iter().position(|id| id == dragged) else { return };
        let item = order.remove(source);
        let Some(destination) = order.iter().position(|id| id == target) else { return };
        order.insert(destination, item);
        self.shell.order = order;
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
        if self.shell.save().is_err() {
            self.issue = Some("窗口设置未能保存");
        }
    }
    fn start_shell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = windows_shell::topmost(window, self.shell.topmost);
        if self.shell.locked {
            let _ = windows_shell::set_resizable(window, false);
        }
        windows_shell::hide_frame_border(window);
        match windows_shell::create_tray() {
            Ok((tray, mut events)) => {
                self.tray = Some(tray);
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

    fn chart(&self, m: &Meter, at: u64, previous: bool) -> impl IntoElement {
        let span = Span::for_meter(m, previous);
        let forecast = (self.show_balance_forecast && !previous)
            .then(|| chart_parity::balance_forecast(&self.snapshot, m, at, self.shell.refresh_minutes))
            .flatten();
        let dim = if self.light { rgb(0x4d5965) } else { rgb(0xaab3bf) };
        let data = model::balance_chart_in(&self.snapshot, m, span);
        let empty = data.runs.is_empty();
        let guide = if self.light { rgba(0x16854caa) } else { rgba(0x43d28aaf) };
        div().flex().flex_col().gap(px(2.))
            .child(div().flex().justify_between().text_size(px(11.)).text_color(dim)
                .child("余额").child("0–100%"))
            .child(div().relative().child(self.plot_with_hover("balance", m, span, data.runs, data.breaks, forecast,
                self.green(), self.muted().alpha(0.35), guide, 100., "%", self.shell.balance_height.pixels(),
                ChartDecor { history_boundaries: history_boundaries(span, at), ..ChartDecor::default() }, vec![]))
                .when(empty, |el| el.child(div().absolute().left(px(4.)).top(px(8.))
                    .text_size(px(10.)).text_color(dim).child(if previous { "上周暂无记录" } else { "暂无连续有效采样" }))))
    }

    fn balance_plot(
        &self, series: Vec<Vec<(f32, f32)>>, forecast: Option<chart_parity::BalanceForecast>,
    ) -> impl IntoElement {
        let guide = if self.light { rgba(0x16854caa) } else { rgba(0x43d28aaf) };
        chart_view::balance_plot(Rc::new(series), Vec::new(), forecast, self.green(), self.muted().alpha(0.35), guide, px(self.shell.balance_height.pixels()))
    }
    fn plot_with_hover(
        &self, kind: &'static str, meter: &Meter, span: Option<Span>, series: Vec<Vec<(f32, f32)>>,
        breaks: Vec<model::PlotBreak>, forecast: Option<chart_parity::BalanceForecast>,
        tone: Rgba, axis: Rgba, guide: Rgba, value_scale: f64, unit: &'static str, height: f32,
        decor: ChartDecor, daily_labels: Vec<(f32, f32, f32, String)>,
    ) -> impl IntoElement {
        let id = format!("{kind}-plot-{}", meter.id.as_deref().unwrap_or("window"));
        let shared = Rc::new(series);
        let has_data = !shared.is_empty() || !daily_labels.is_empty();
        let hover_series = shared.clone();
        let bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
        let measured = bounds.clone();
        let tooltip_bounds = bounds.clone();
        div().id(SharedString::from(id)).relative()
            .on_prepaint(move |rect, _, _| measured.set(Some(rect)))
            .when(has_data, |el| el.tooltip(move |window, cx| {
                let text = tooltip_bounds.get().and_then(|rect| {
                    let width = rect.size.width.as_f32();
                    if width <= 0. { return None; }
                    let x = (window.mouse_position().x - rect.left()).as_f32() / width;
                    let height = rect.size.height.as_f32();
                    if height <= 0. { return None; }
                    let pointer_y = (window.mouse_position().y - rect.top()).as_f32() / height;
                    let nearest = chart_parity::nearest_in_runs(&hover_series, x, 2. / width);
                    if nearest.is_none_or(|(_, y)| (pointer_y - (0.94 - 0.88 * y)).abs() * height > 3.) {
                        if let Some((_, _, _, label)) = daily_labels.iter().find(|(from, to, value, _)|
                            (*from..*to).contains(&x) && (0.94 - 0.88 * *value..=0.94).contains(&pointer_y))
                        {
                            return Some(label.clone());
                        }
                    }
                    let (sample_x, sample_y) = nearest?;
                    let span = span?;
                    let time = span.start.saturating_add((sample_x as f64 * span.duration() as f64) as u64);
                    let label = chart_parity::local_reset_label(time)?;
                    Some(format!("{label} · {:.2}{unit}", sample_y as f64 * value_scale))
                }).unwrap_or_else(|| "该位置没有连续采样".into());
                Tooltip::new(text).build(window, cx)
            }))
            .child(chart_view::decorated_plot(shared, breaks, forecast, tone, axis, guide, px(height), decor))
    }
    fn rate_chart(&self, meter: &Meter, at: u64, rows: Option<&[Value]>, previous: bool) -> impl IntoElement {
        let dim = if self.light { rgb(0x4d5965) } else { rgb(0xaab3bf) };
        let blue = if self.light { rgb(0x1564ad) } else { rgb(0x74b5ff) };
        let codex = rows.is_none();
        let rows = rows.or_else(|| self.snapshot["history"].as_array().map(Vec::as_slice)).unwrap_or_default();
        let span = Span::for_meter(meter, previous);
        let mode = if codex { self.shell.daily_usage_mode } else { DailyUsageMode::Off };
        let mut days = Vec::new();
        let series = span.map(|span| {
            let history = history_model::series_in(rows, meter, codex, span);
            let mut series = rate_model::chart_runs(&history.runs, span, at, self.shell.show_recommended);
            if mode != DailyUsageMode::Off {
                days = rate_model::daily_usage(&history.runs, span,
                    &chart_parity::day_segments(span.end, span.duration(), at));
                if mode == DailyUsageMode::Rate { series.include_daily_rates(&days); }
            }
            series
        });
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
                from: (x, y), to: (1., y), depleted: false,
            })),
            None => (Vec::new(), None),
        };
        let empty = runs.is_empty();
        div().flex().flex_col().gap(px(2.))
            .child(div().flex().justify_between().text_size(px(11.)).text_color(dim)
                .child(if percent { "消耗 · 日累计（%）" } else { "消耗" })
                .child(format!("0–{maximum:.0}% / h")))
            .child(div().relative().child(self.plot_with_hover("rate", meter, span, runs, Vec::new(), guide,
                blue, dim.alpha(0.35), rgba(0xe5bd7273), maximum, "% / h", self.shell.rate_height.pixels(),
                ChartDecor { bars, history_boundaries: history_boundaries(span, at) }, labels))
                .when(empty, |el| el.child(div().absolute().left(px(4.)).top(px(8.))
                    .text_size(px(10.)).text_color(dim).child("需连续有效采样满 30 分钟"))))
    }

    fn previous_window(&self, meter: &Meter, at: u64) -> impl IntoElement {
        let dim = self.muted();
        let span = Span::for_meter(meter, true);
        let mut block = div().flex().flex_col().gap(px(2.))
            .child(div().text_size(px(12.)).child(format!("{} · 上周", meter.label)));
        let Some(span) = span else {
            return block.child(div().text_size(px(10.)).text_color(dim).child("缺少当前窗口时间，无法定位上周"));
        };
        if self.chart { block = block.child(self.chart(meter, at, true)); }
        if self.shell.rate_chart { block = block.child(self.rate_chart(meter, at, None, true)); }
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
        let summary = if collapsed {
            let used = model::meters(data).map(|m| 100. - m.remaining).next()
                .or_else(|| data["tokenWindow"]["usedPercent"].as_f64());
            used.map(|n| format!("已用 {n:.0}%")).unwrap_or_else(|| {
                if provider["error"].is_string() { "读取失败".into() } else { "暂无额度".into() }
            })
        } else {
            String::new()
        };
        let badge = data["planType"].as_str().or_else(|| data["level"].as_str()).unwrap_or("");
        let key = id.to_owned();
        let drag = ProviderDrag { id: id.to_owned(), title: title.to_owned() };
        div().id(SharedString::from(format!("provider-header-{id}")))
            .flex().items_center().justify_between().gap(px(5.)).cursor_pointer()
            .text_size(px(15.)).font_weight(FontWeight::SEMIBOLD)
            .child(div().flex().items_center().gap(px(6.)).child(title.to_owned())
                .when(!badge.is_empty(), |el| el.child(div().px(px(5.)).py(px(1.))
                    .rounded(px(5.)).bg(self.track()).text_size(px(10.))
                    .text_color(self.muted()).child(badge.to_uppercase()))))
            .child(div().flex().gap(px(6.)).items_center().text_size(px(11.)).text_color(self.muted())
                .child(summary).child(if collapsed { "▸" } else { "▾" })
                .child(div().id(SharedString::from(format!("reorder-{id}")))
                    .px(px(4.)).cursor_move().text_color(self.muted()).child("⠿")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .on_drag(drag, |info: &ProviderDrag, _, _, cx| cx.new(|_| info.clone()))))
            .on_click(cx.listener(move |deck, _, _, cx| {
                if deck.gesture.moved() { return; }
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
            QuickAction::RateGuide => self.shell.show_recommended = !self.shell.show_recommended,
            QuickAction::DailyUsage(mode) => self.shell.daily_usage_mode = mode,
            QuickAction::LastWeek => self.shell.show_last_week = !self.shell.show_last_week,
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
                            Theme::change(if light { ThemeMode::Light } else { ThemeMode::Dark }, None, cx);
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
        let daily_mode = div().children(DailyUsageMode::ALL.into_iter().enumerate().map(|(index, (mode, label))| {
            self.setting_button(SharedString::from(format!("daily-use-{index}")), label, self.shell.daily_usage_mode == mode)
                .on_click(cx.listener(move |deck, _, settings, cx| {
                    deck.shell.daily_usage_mode = mode;
                    deck.save_shell(); settings.refresh(); cx.notify();
                }))
        }));
        let last_week = div().child(self.setting_button("previous-week", "显示上周用量", self.shell.show_last_week)
            .on_click(cx.listener(|deck, _, settings, cx| {
                deck.shell.show_last_week = !deck.shell.show_last_week;
                deck.save_shell(); settings.refresh(); cx.notify();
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
        self.card("额度与外观")
            .child(self.setting_row("主题", theme))
            .child(self.setting_row("卡片不透明度", opacity))
            .child(self.setting_row("刷新间隔", interval))
            .child(self.setting_row("余额趋势图", charts))
            .child(self.setting_row("余额预测线", balance))
            .child(self.setting_row("消耗速率", consumption))
            .child(self.setting_row("消耗推荐线", rate_guide))
            .child(self.setting_row("Codex 每日消耗量", daily_mode))
            .child(self.setting_row("Codex 历史视图", last_week))
            .child(self.setting_row("窗口", desktop))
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
                if self.shell.show_last_week {
                    cd = cd.child(self.previous_window(&m, at));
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
                    cd = cd.child(self.chart(&m, at, false));
                }
                if self.shell.rate_chart {
                    cd = cd.child(self.rate_chart(&m, at, None, false));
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
                    .when(n > 0., |el| el.tooltip(move |window, cx| Tooltip::new(details.clone()).build(window, cx)))
                    .child(label).child(format!("共 {n} 张可用")));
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
                            card = card.child(self.rate_chart(&m, now(), Some(history), false));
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
        card_items.sort_by_key(|(id, _)| self.shell.order.iter().position(|saved| saved == id).unwrap_or(usize::MAX));
        let mut known = vec!["codex".to_owned(), "glm".to_owned()];
        known.extend(self.suppliers.iter().filter_map(|item| item.meta["id"].as_str().map(str::to_owned)));
        card_content = card_content.children(card_items.into_iter().map(|(id, card)| {
            let target = id.clone();
            let known = known.clone();
            div().id(SharedString::from(format!("provider-drop-{id}")))
                .on_drop(cx.listener(move |deck, drag: &ProviderDrag, _, cx| {
                    deck.reorder_providers(&drag.id, &target, &known);
                    deck.save_shell(); cx.notify();
                })).child(card)
        }));
        let footer_height = measured_footer.clone();
        let card_content = card_content.on_prepaint(move |bounds, window, _| {
            if !auto_fit { return; }
            let content_height = bounds.size.height.as_f32();
            window.on_next_frame(move |window, cx| {
                let footer = footer_height.get();
                let desired = content_height + footer + 40.; // root, stack padding and gap
                let max_height = window.display(cx).map(|display| display.visible_bounds().size.height.as_f32() * 0.75)
                    .unwrap_or(720.);
                let min_height = (footer + 100.).min(max_height);
                let height = desired.clamp(min_height, max_height);
                window.resize(size(window.viewport_size().width, px(height)));
            });
        });
        let cards = div().id("quota-deck-scroll").flex().flex_col().flex_1().min_h(px(0.))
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
        let usage_mode = self.shell.daily_usage_mode;
        let show_last_week = self.shell.show_last_week;
        let chart = self.chart;
        let balance = self.show_balance_forecast;
        let balance_height = self.shell.balance_height;
        let rate_height = self.shell.rate_height;
        let rate_chart = self.shell.rate_chart;
        let rate_guide = self.shell.show_recommended;
        let pinned = self.shell.topmost;
        let locked = self.shell.locked;
        let busy = self.busy;
        let refresh_minutes = self.shell.refresh_minutes;
        let can_hide = self.tray.is_some();
        // No fill on the window-sized root or its scrolling stack. Individual
        // cards and the status bar are the only background surfaces.
        div()
            .id("quota-widget")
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
            .child(cards)
            .child(footer)
            .on_mouse_down(MouseButton::Left, cx.listener(|deck, event: &MouseDownEvent, _, _| {
                deck.gesture.press(event.position.x.as_f32(), event.position.y.as_f32(), deck.shell.locked);
            }))
            .on_mouse_move(cx.listener(|deck, event: &MouseMoveEvent, window, cx| {
                if deck.gesture.movement(event.position.x.as_f32(), event.position.y.as_f32(), event.dragging())
                    && !windows_shell::begin_window_drag(window)
                {
                    deck.issue = Some("无法拖动窗口");
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|deck, _: &MouseUpEvent, _, _| deck.gesture.release()))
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
                        }
                    })
                    .submenu("消耗速率图", window, cx, {
                        let deck = menu_deck.clone();
                        move |mut menu, _, _| {
                            for (label, height) in [("关闭", None), ("低", Some(ChartHeight::Low)),
                                ("中", Some(ChartHeight::Medium)), ("高", Some(ChartHeight::High))] {
                                let checked = if let Some(h) = height { rate_chart && rate_height == h } else { !rate_chart };
                                menu = menu.item(menu_item(deck.clone(), QuickAction::RateSize(height), label.into(), checked, true));
                            }
                            menu.separator().item(menu_item(deck.clone(), QuickAction::RateGuide, "显示推荐速率线".into(), rate_guide, true))
                        }
                    })
                    .submenu("每日消耗量（Codex）", window, cx, {
                        let deck = deck.clone();
                        move |mut menu, _, _| {
                            for (mode, label) in DailyUsageMode::ALL {
                                menu = menu.item(menu_item(deck.clone(), QuickAction::DailyUsage(mode), label.into(), usage_mode == mode, true));
                            }
                            menu
                        }
                    })
                    .submenu("窗口", window, cx, {
                        let deck = menu_deck.clone();
                        move |menu, _, _| menu
                            .item(menu_item(deck.clone(), QuickAction::Pin, "始终置顶".into(), pinned, true))
                            .item(menu_item(deck.clone(), QuickAction::Lock, "锁定位置和大小".into(), locked, true))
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
                    Theme::change(if shell.light { ThemeMode::Light } else { ThemeMode::Dark }, None, cx);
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
