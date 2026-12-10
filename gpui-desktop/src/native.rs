use crate::{
    chart_parity,
    forecast::{self, Mode, RatePlot},
    model::{self, Meter},
    windows_shell::{self, CardOpacity, TrayAction},
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use quota_deck_rust::{extra_service::ExtraService, providers};
use serde_json::Value;
use std::{
    collections::HashMap,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Clone)]
enum QuickAction {
    Refresh, Separator, Provider(String), Chart, Balance, Dates, Settings, Pin, Lock, Hide, Quit,
    RateChart, Predict(Mode),
}

struct Deck {
    quick_open: bool,
    snapshot: Arc<Value>,
    mode: Mode,
    forecast_revision: u64,
    plots: Vec<Arc<RatePlot>>,
    runtime: Option<tokio::runtime::Runtime>,
    shell: windows_shell::Preferences,
    tray: Option<tray_icon::TrayIcon>,
    extras: Arc<ExtraService>,
    suppliers: Vec<Supplier>,
    extra_history: HashMap<String, Vec<Value>>,
    busy: bool,
    light: bool,
    chart: bool,
    show_balance_forecast: bool,
    settings_window: Option<WindowHandle<SettingsPanel>>,
    settings_pending: bool,
    smoke: bool,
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
    let enabled: Vec<Value> = sources.into_iter().filter(|s| s["saved"] == true).collect();
    for group in enabled.chunks(4) {
        let mut tasks = tokio::task::JoinSet::new();
        for meta in group.iter().cloned() {
            let service = service.clone();
            let path = profile.clone();
            tasks.spawn(async move {
                let (Some(id), Some(rev)) = (meta["id"].as_str(), meta["revision"].as_str()) else {
                    return None;
                };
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
        let revision = self.forecast_revision;
        let snapshot = self.snapshot.clone();
        let mode = self.mode;
        let task = cx
            .background_executor()
            .spawn(async move { forecast::calculate(&snapshot, mode, now()) });
        cx.spawn(async move |view, cx| {
            let plots = task
                .await
                .unwrap_or_default()
                .into_iter()
                .map(Arc::new)
                .collect();
            let _ = view.update(cx, |view, cx| {
                if view.forecast_revision == revision {
                    view.plots = plots;
                    cx.notify();
                }
            });
        })
        .detach();
    }
    fn start_forecast_clock(&mut self, cx: &mut Context<Self>) {
        self.rebuild_forecast(cx);
        let executor = cx.background_executor().clone();
        cx.spawn(async move |view, cx| {
            loop {
                executor.timer(Duration::from_secs(60)).await;
                if view
                    .update(cx, |view, cx| {
                        if view.chart
                            && view.mode != Mode::Off
                            && !view.busy
                            && view.snapshot["history"]
                                .as_array()
                                .is_some_and(|h| !h.is_empty())
                        {
                            view.rebuild_forecast(cx);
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
    fn change_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.mode = mode;
        self.plots.clear();
        self.rebuild_forecast(cx);
        if let Some(path) = settings_path() {
            if save_mode(&path, mode).is_err() {
                self.issue = Some("预测设置未能保存，本次运行仍可使用");
            }
        }
        cx.notify();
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
            history.push(serde_json::json!({"timestampMs":t,"sampleIntervalMs":300000,"data":{"windows":windows}}));
            if history.len() > 2016 {
                history.remove(0);
            }
        }
        self.suppliers = items;
    }
    fn request_refresh(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.smoke {
            return;
        }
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
        self.issue = None;
        let extras = self.extras.clone();
        let task = rt.spawn(async move {
            let client = providers::client().map_err(|_| "无法创建 HTTPS 客户端")?;
            let profile = profile();
            let approved = profile.as_ref().ok().cloned();
            Ok::<_, &'static str>(tokio::join!(
                providers::refresh(&client, profile.as_deref().map_err(|e| *e), 5),
                approved_sources(extras, approved)
            ))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await.unwrap_or(Err("额度查询已中止"));
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok((snapshot, suppliers)) => {
                        this.apply_suppliers(suppliers);
                        this.snapshot = Arc::new(snapshot);
                        this.plots.clear();
                        this.rebuild_forecast(cx);
                    }
                    Err(e) => this.issue = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn save_shell(&mut self) {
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
        if !self.smoke {
            let executor = cx.background_executor().clone();
            cx.spawn(async move |this, cx| {
                loop {
                    executor.timer(Duration::from_secs(300)).await;
                    if this
                        .update(cx, |deck, cx| {
                            deck.request_refresh(cx);
                        })
                        .is_err()
                    {
                        break;
                    }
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
    fn meter_heading(&self, m: &Meter, dated: bool, codex: bool) -> Div {
        let reset = (!dated).then(|| m.reset_at).flatten().map(|t| {
            let min = t.saturating_sub(now()) / 60_000;
            format!(" · {}h {:02}m 重置", min / 60, min % 60)
        }).unwrap_or_default();
        div()
            .flex()
            .justify_between()
            .child(format!("{}{reset}", m.label))
            .child(div().text_color(if codex { self.codex_tone(m) } else { self.meter_tone(m) })
                .child(format!("{:.0}%", if codex { 100. - m.remaining } else { m.remaining })))
    }

    fn meter_tone(&self, m: &Meter) -> Rgba {
        if m.remaining < 15. {
            rgb(0xff6568)
        } else if m.remaining < 40. {
            rgb(0xeab308)
        } else {
            self.green()
        }
    }

    fn codex_tone(&self, m: &Meter) -> Rgba {
        if m.remaining <= 10. { rgb(0xff6568) }
        else if m.remaining <= 25. { rgb(0xeab308) }
        else { self.green() }
    }

    fn meter_bar(&self, m: &Meter) -> Div {
        div().h(px(5.)).rounded(px(3.)).bg(self.track()).child(
            div().w(relative(m.remaining as f32 / 100.)).h_full().rounded(px(3.))
                .bg(self.meter_tone(m)),
        )
    }

    fn meter(&self, m: &Meter) -> Div {
        div().flex().flex_col().gap(px(4.))
            .child(self.meter_heading(m, false, false))
            .child(self.meter_bar(m))
    }

    fn meter_calendar(&self, m: &Meter, days: Vec<chart_parity::DaySegment>, at: u64) -> Div {
        let ink = if self.light { rgb(0x142030) } else { rgb(0xe4e9f0) };
        let dim = if self.light { rgb(0x4d5965) } else { rgb(0xaab3bf) };
        let elapsed = match (m.reset_at, m.period_ms) {
            (Some(end), Some(period)) if period > 0 =>
                ((at.saturating_sub(end.saturating_sub(period))) as f64 / period as f64).clamp(0., 1.) as f32,
            _ => 0.,
        };
        let mut bar = div().relative().h(px(5.)).rounded(px(3.)).overflow_hidden().bg(self.track())
            .child(div().absolute().left(px(0.)).top(px(0.)).h_full().w(relative(elapsed)).bg(self.track()))
            .child(div().absolute().left(px(0.)).top(px(0.)).h_full()
                .w(relative(1. - m.remaining as f32 / 100.)).rounded(px(3.)).bg(self.codex_tone(m)));
        if days.is_empty() { return bar; }
        let mut labels = div().relative().h(px(14.)).text_size(px(10.));
        for (i, day) in days.into_iter().enumerate() {
            if i > 0 {
                bar = bar.child(div().absolute().left(relative(day.start)).top(px(0.))
                    .w(px(1.)).h_full().bg(self.panel()));
            }
            labels = labels.child(
                div().absolute().left(relative(day.start)).w(relative(day.end - day.start))
                    .overflow_hidden().text_color(if day.today { ink } else { dim })
                    .child(day.label),
            );
        }
        let mut timeline = div().flex().flex_col().gap(px(2.)).child(bar).child(labels);
        if let Some(end) = m.reset_at {
            let mins = end.saturating_sub(at) / 60_000;
            let countdown = if mins >= 1440 {
                format!("{} 天 {} 小时后重置", mins / 1440, mins / 60 % 24)
            } else if mins > 0 {
                format!("{}h {:02}m 后重置", mins / 60, mins % 60)
            } else {
                "即将重置".to_owned()
            };
            let label = chart_parity::local_reset_label(end).unwrap_or_default();
            timeline = timeline.child(div().flex().justify_between().text_size(px(10.))
                .text_color(dim).child(countdown).child(label));
        }
        timeline
    }

    fn chart(&self, m: &Meter, at: u64) -> impl IntoElement {
        let forecast = self.show_balance_forecast
            .then(|| chart_parity::balance_forecast(&self.snapshot, m, at))
            .flatten();
        let dim = if self.light { rgb(0x4d5965) } else { rgb(0xaab3bf) };
        div().flex().flex_col().gap(px(2.))
            .child(div().flex().justify_between().text_size(px(10.)).text_color(dim)
                .child("余额").child("0–100%"))
            .child(self.balance_plot(model::balance_runs(&self.snapshot, m), forecast))
    }

    fn balance_plot(
        &self, series: Vec<Vec<(f32, f32)>>, forecast: Option<chart_parity::BalanceForecast>,
    ) -> impl IntoElement {
        let tone = self.green();
        let guide = if self.light { rgba(0x16854caa) } else { rgba(0x43d28aaf) };
        canvas(
            |_, _, _| (),
            move |bounds: Bounds<Pixels>, _, window: &mut Window, _| {
                let point_for = |(x, y): (f32, f32)| point(
                    bounds.origin.x + bounds.size.width * x,
                    bounds.origin.y + bounds.size.height * (0.94 - 0.88 * y),
                );
                for run in &series {
                    let mut points = run.iter().copied().map(point_for);
                    let Some(first) = points.next() else { continue };
                    let mut path = PathBuilder::stroke(px(1.5));
                    path.move_to(first);
                    for p in points { path.line_to(p); }
                    if let Ok(path) = path.build() { window.paint_path(path, tone); }
                }
                if let Some(forecast) = &forecast {
                    let a = point_for(forecast.from);
                    let b = point_for(forecast.to);
                    let dx = (b.x - a.x).as_f32();
                    let dy = (b.y - a.y).as_f32();
                    let length = dx.hypot(dy);
                    if length.is_finite() && length > 0.01 {
                        let along = |d: f32| point(a.x + px(dx * d / length), a.y + px(dy * d / length));
                        let mut path = PathBuilder::stroke(px(1.2));
                        let mut d = 0.0_f32;
                        while d < length {
                            path.move_to(along(d));
                            path.line_to(along((d + 3.).min(length)));
                            d += 6.;
                        }
                        if forecast.depleted {
                            let r = px(2.5);
                            path.move_to(point(b.x - r, b.y));
                            path.line_to(point(b.x, b.y - r));
                            path.line_to(point(b.x + r, b.y));
                            path.line_to(point(b.x, b.y + r));
                            path.line_to(point(b.x - r, b.y));
                        }
                        if let Ok(path) = path.build() { window.paint_path(path, guide); }
                    }
                }
            },
        )
        .w_full()
        .h(px(49.))
    }
    fn rate_chart(&self, plot: Arc<RatePlot>) -> impl IntoElement {
        let scale = format!("0–{}% / h", plot.max);
        let tone = if self.light { rgb(0x2773bb) } else { rgb(0x78bfff) };
        let guide_color = if self.light {
            rgba(0xa06e2cbf)
        } else {
            rgba(0xe5bd72b0)
        };
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(div().flex().justify_between().text_size(px(10.)).text_color(self.muted()).child("消耗").child(scale))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds: Bounds<Pixels>, _, window: &mut Window, _| {
                        let point_for = |[x, y]: [f32; 2]| {
                            point(
                                bounds.origin.x + bounds.size.width * x,
                                bounds.origin.y + bounds.size.height * (0.97 - 0.94 * y),
                            )
                        };
                        for run in &plot.rates {
                            let mut points = run.iter().copied().map(point_for);
                            let Some(first) = points.next() else { continue };
                            let mut path = PathBuilder::stroke(px(1.3));
                            path.move_to(first);
                            for p in points {
                                path.line_to(p);
                            }
                            if let Ok(path) = path.build() {
                                window.paint_path(path, tone);
                            }
                        }
                        // Dash in screen coordinates so zoom/scaling doesn't stretch the dash pattern.
                        let mut path = PathBuilder::stroke(px(1.4));
                        let mut phase = 0.0_f32;
                        const ON: f32 = 4.;
                        const PERIOD: f32 = 7.;
                        for pair in plot.guide.windows(2) {
                            let a = point_for(pair[0]);
                            let b = point_for(pair[1]);
                            let dx = (b.x - a.x).as_f32();
                            let dy = (b.y - a.y).as_f32();
                            let len = dx.hypot(dy);
                            if !(len.is_finite() && len > 0.0001) {
                                continue;
                            }
                            let along =
                                |r: f32| point(a.x + px(dx * r / len), a.y + px(dy * r / len));
                            let mut offset = 0.;
                            while len - offset > 0.0001 {
                                let draw = phase < ON;
                                let boundary = if draw { ON } else { PERIOD };
                                let step = (boundary - phase).min(len - offset);
                                if step <= 0.0001 {
                                    phase = if draw { ON } else { 0. };
                                    continue;
                                }
                                if draw {
                                    path.move_to(along(offset));
                                    path.line_to(along(offset + step));
                                }
                                offset += step;
                                phase = (phase + step) % PERIOD;
                            }
                        }
                        if !plot.guide.is_empty() {
                            if let Ok(path) = path.build() {
                                window.paint_path(path, guide_color);
                            }
                        }
                    },
                )
                .w_full()
                .h(px(48.)),
            )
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
        div().id(SharedString::from(format!("provider-header-{id}")))
            .flex().items_center().justify_between().gap(px(5.)).cursor_pointer()
            .text_size(px(14.)).font_weight(FontWeight::SEMIBOLD)
            .child(title.to_owned())
            .when(!badge.is_empty(), |el| el.child(div().text_size(px(11.)).text_color(self.muted()).child(badge.to_owned())))
            .child(div().flex().gap(px(6.)).items_center().text_size(px(11.)).text_color(self.muted())
                .child(summary).child(if collapsed { "▸" } else { "▾" }))
            .on_click(cx.listener(move |deck, _, _, cx| {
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

    fn open_quick_menu(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.quick_open = !self.quick_open;
        cx.stop_propagation();
        cx.notify();
    }

    fn dismiss_quick_menu(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.quick_open {
            self.quick_open = false;
            cx.notify();
        }
    }

    fn quick_menu(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let suppliers = self.suppliers.iter().filter_map(|s| {
            if s.meta["visible"] == false { return None; }
            Some((s.meta["id"].as_str()?.to_owned(), s.meta["name"].as_str().unwrap_or("自定义供应商").to_owned()))
        });
        let providers: Vec<_> = [("codex".to_owned(), "Codex".to_owned()),
            ("glm".to_owned(), "GLM Coding Plan".to_owned())].into_iter().chain(suppliers).collect();
        let visible = providers.iter().filter(|(id, _)| !self.shell.hidden.contains(id)).count();
        let mut items = Vec::new();
        let mut add = |action, title: String, checked, enabled| {
            items.push((action, title, checked, enabled));
        };
        add(QuickAction::Refresh, "立即刷新".into(), false, !self.busy);
        add(QuickAction::Separator, String::new(), false, false);
        for (id, name) in providers {
            let shown = !self.shell.hidden.contains(&id);
            add(QuickAction::Provider(id), format!("显示 {name}"), shown, !shown || visible > 1);
        }
        add(QuickAction::Separator, String::new(), false, false);
        add(QuickAction::Dates, "Codex 按天显示".into(), self.shell.codex_daily, true);
        add(QuickAction::Chart, "显示余额趋势图".into(), self.chart, true);
        add(QuickAction::RateChart, "显示消耗速率图".into(), self.shell.rate_chart, true);
        add(QuickAction::Balance, "显示余额预测线".into(), self.show_balance_forecast, true);
        for mode in Mode::ALL {
            add(QuickAction::Predict(mode), format!("消耗预测：{}", mode.label()), self.mode == mode, true);
        }
        add(QuickAction::Separator, String::new(), false, false);
        add(QuickAction::Pin, "始终置顶".into(), self.shell.topmost, true);
        add(QuickAction::Lock, "锁定位置和大小".into(), self.shell.locked, true);
        add(QuickAction::Settings, "设置…".into(), false, true);
        add(QuickAction::Hide, "隐藏到托盘".into(), false, self.tray.is_some());
        add(QuickAction::Quit, "退出".into(), false, true);
        div().id("quota-quick-menu")
            .absolute().right(px(10.)).top(px(10.)).w(px(258.)).max_h(relative(0.92))
            .overflow_y_scroll().rounded(px(9.)).border_1().border_color(self.track())
            .bg(self.surface(255)).shadow_md().p(px(5.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(items.into_iter().enumerate().map(|(i, (action, title, checked, enabled))| {
                let hover = self.track();
                div().id(SharedString::from(format!("quick-item-{i}"))).w_full()
                    .when(title.is_empty(), |el| el.h(px(1.)).my(px(4.)).bg(self.track()))
                    .when(!title.is_empty(), |el| el.flex().gap(px(6.)).px(px(7.)).py(px(4.)).rounded(px(4.))
                        .text_color(if enabled { self.ink() } else { self.muted() })
                        .child(div().w(px(12.)).child(if checked { "✓" } else { " " })).child(title))
                    .when(enabled, |el| el.cursor_pointer().hover(move |style| style.bg(hover))
                        .on_click(cx.listener(move |deck, _, window, cx| {
                            deck.apply_quick_action(action.clone(), window, cx);
                        })))
            }))
    }

    fn apply_quick_action(&mut self, action: QuickAction, window: &mut Window, cx: &mut Context<Self>) {
        self.quick_open = false;
        cx.notify();
        match action {
            QuickAction::Refresh => { self.request_refresh(cx); return; }
            QuickAction::Settings => { self.open_settings(window, cx, false); return; }
            QuickAction::Hide => { let _ = windows_shell::hide(window); return; }
            QuickAction::Quit => { cx.quit(); return; }
            QuickAction::Separator => return,
            QuickAction::Provider(id) => windows_shell::toggle(&mut self.shell.hidden, &id),
            QuickAction::Chart => self.chart = !self.chart,
            QuickAction::RateChart => { self.shell.rate_chart = !self.shell.rate_chart; if self.shell.rate_chart { self.rebuild_forecast(cx); } }
            QuickAction::Balance => self.show_balance_forecast = !self.show_balance_forecast,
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
            QuickAction::Predict(mode) => { self.change_mode(mode, cx); }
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
        let pinned = self.shell.topmost;
        let owner = cx.entity();
        // Finish the main-window event before constructing or reading the settings view.
        App::defer(cx, move |app| {
            let deck = owner.downgrade();
            let bounds = Bounds::centered(None, size(px(440.), px(365.)), app);
            let opening = app.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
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
            .px(px(7.))
            .py(px(3.))
            .rounded(px(6.))
            .border_1()
            .border_color(if selected { self.green() } else { self.track() })
            .text_color(if selected { self.green() } else { self.ink() })
            .hover(move |style| style.bg(hover))
            .child(label)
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
        let charts = div().child(
            self.setting_button("chart", if self.chart { "显示" } else { "隐藏" }, self.chart)
                .on_click(cx.listener(|s, _, settings, cx| {
                    s.chart = !s.chart;
                    if s.chart { s.rebuild_forecast(cx); }
                    s.save_shell();
                    settings.refresh();
                    cx.notify();
                })),
        );
        let rate_shown = self.shell.rate_chart;
        let rate = div().child(
            self.setting_button("rate-chart", if rate_shown { "显示" } else { "隐藏" }, rate_shown)
                .on_click(cx.listener(|s, _, settings, cx| {
                    s.shell.rate_chart = !s.shell.rate_chart;
                    if s.shell.rate_chart { s.rebuild_forecast(cx); }
                    s.save_shell();
                    settings.refresh();
                    cx.notify();
                })),
        );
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
        let forecast = div().children(Mode::ALL.into_iter().map(|mode| {
            self.setting_button(mode.key(), mode.label(), self.mode == mode)
                .on_click(cx.listener(move |deck, _, settings, cx| {
                    deck.change_mode(mode, cx);
                    settings.refresh();
                }))
        }));
        self.card("额度与外观")
            .child(self.setting_row("主题", theme))
            .child(self.setting_row("卡片不透明度", opacity))
            .child(self.setting_row("余额趋势图", charts))
            .child(self.setting_row("余额预测线", balance))
            .child(self.setting_row("消耗速率图", rate))
            .child(self.setting_row("消耗预测", forecast))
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
            assert!(chart_parity::balance_forecast(&self.snapshot, &meters[1], at).is_some());
            for mode in Mode::ALL {
                let plots =
                    forecast::calculate(&self.snapshot, mode, now()).expect("forecast demo");
                let weekly = plots.iter().find(|p| p.id == "secondary_window").unwrap();
                assert_eq!(weekly.guide.is_empty(), mode == Mode::Off);
                if mode == Mode::Simple {
                    self.plots = plots.into_iter().map(Arc::new).collect();
                }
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
        let mut cd = self.card_frame().child(self.provider_header("codex", "Codex", codex, cx));
        if show_codex && !self.shell.collapsed.contains("codex") {
            if let Some(s) = codex["error"].as_str() {
                cd = cd.child(s.to_owned());
            } else if self.busy && codex["data"].is_null() {
                cd = cd.child("正在读取额度…");
            }
            let at = now();
            for m in model::meters(&codex["data"]) {
                let days = match (m.reset_at, m.period_ms) {
                    (Some(end), Some(period)) if self.shell.codex_daily && period == 7 * 24 * 3_600_000 =>
                        chart_parity::day_segments(end, period, at),
                    _ => Vec::new(),
                };
                cd = cd.child(self.meter_heading(&m, !days.is_empty(), true));
                if self.chart && self.snapshot["history"].as_array().is_some_and(|h| !h.is_empty()) {
                    cd = cd.child(self.chart(&m, at));
                }
                if self.shell.rate_chart
                    && let Some(plot) = self.plots.iter().find(|p| Some(p.id.as_str()) == m.id.as_deref())
                    && (!plot.rates.is_empty() || !plot.guide.is_empty())
                {
                    cd = cd.child(self.rate_chart(plot.clone()));
                }
                cd = cd.child(self.meter_calendar(&m, days, at));
            }
            if let Some(n) = codex["data"]["credits"].as_f64() {
                cd = cd.child(format!("重置额度 {n}"));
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
                if self.shell.collapsed.contains(id) { return Some(card); }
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
                Some(card)
            })
            .collect();
        let status = if self.busy {
            "刷新中…".to_owned()
        } else {
            [codex, glm].iter().filter_map(|provider| provider["dataAt"].as_u64()).max()
                .and_then(chart_parity::local_reset_label)
                .and_then(|s| s.split_once(' ').map(|(_, time)| format!("更新 {time} · 每 5 分钟刷新")))
                .unwrap_or_else(|| "等待可用额度数据".to_owned())
        };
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
            .text_size(px(11.))
            .child(
                div()
                    .flex_1()
                    .px(px(4.))
                    .text_color(self.muted())
                    .child(status)
                    .when(!self.shell.locked, |el| el.window_control_area(WindowControlArea::Drag)),
            )
            .child(
                self.setting_button("lock", if self.shell.locked { "解锁" } else { "锁定" }, self.shell.locked)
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
                self.setting_button("refresh", "刷新", false)
                    .on_click(cx.listener(Self::refresh)),
            )
            .child(
                self.setting_button("settings", "设置", false)
                    .on_click(cx.listener(|deck, _, window, cx| deck.open_settings(window, cx, false))),
            );
        let cards = div()
            .id("quota-deck-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .gap(px(14.))
            .px(px(10.))
            .py(px(7.))
            .children(self.issue.map(|issue| {
                div().px(px(8.)).py(px(4.)).rounded(px(6.)).bg(self.panel()).child(issue)
            }));
        let cards = cards.children(show_codex.then_some(cd)).children(show_glm.then_some(gl)).children(custom);
        // No fill on the window-sized root or its scrolling stack. Individual
        // cards and the status bar are the only background surfaces.
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(10.))
            .text_size(px(13.))
            .text_color(self.ink())
            .relative()
            .child(cards)
            .child(footer)
            .children(self.quick_open.then(|| self.quick_menu(cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::dismiss_quick_menu))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::open_quick_menu))
    }
}

pub fn run() {
    let smoke = std::env::args().any(|a| a == "--smoke-test");
    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        // A transparent GPUI window without the Base Root's opaque theme background.
        let bounds = Bounds::centered(None, size(px(414.), px(568.)), cx);
        let opening = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: None,
                window_background: WindowBackgroundAppearance::Transparent,
                window_min_size: Some(size(px(342.), px(350.))),
                ..Default::default()
            },
            move |window, cx| {
                cx.new(|cx| {
                    let mode = if smoke {
                        Mode::Simple
                    } else {
                        settings_path()
                            .as_deref()
                            .and_then(read_mode)
                            .or_else(|| {
                                profile()
                                    .ok()
                                    .and_then(|p| read_mode(&p.join("layout.json")))
                            })
                            .unwrap_or_default()
                    };
                    let shell = if smoke {
                        windows_shell::Preferences::default()
                    } else {
                        windows_shell::Preferences::load()
                    };
                    let mut view = Deck {
                        quick_open: false,
                        snapshot: Arc::new(model::startup_snapshot(smoke, now())),
                        mode,
                        forecast_revision: 0,
                        plots: Vec::new(),
                        runtime: None,
                        shell: shell.clone(),
                        tray: None,
                        extras: Arc::new(ExtraService::default()),
                        suppliers: vec![],
                        extra_history: HashMap::new(),
                        busy: false,
                        light: shell.light,
                        chart: shell.chart,
                        show_balance_forecast: shell.show_balance_forecast,
                        settings_window: None,
                        settings_pending: false,
                        smoke,
                        issue: None,
                    };
                    if !smoke {
                        view.request_refresh(cx);
                    }
                    view.start_shell(window, cx);
                    if !smoke {
                        view.start_forecast_clock(cx);
                    }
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
