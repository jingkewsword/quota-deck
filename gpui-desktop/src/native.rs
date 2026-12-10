use crate::{
    forecast::{self, Mode, RatePlot},
    model::{self, Meter},
    windows_shell::{self, TrayAction},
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

struct Deck {
    snapshot: Arc<Value>,
    mode: Mode,
    mode_panel: bool,
    forecast_revision: u64,
    plots: Vec<Arc<RatePlot>>,
    runtime: Option<tokio::runtime::Runtime>,
    shell: windows_shell::Preferences,
    tray: Option<tray_icon::TrayIcon>,
    extras: Arc<ExtraService>,
    suppliers: Vec<Supplier>,
    extra_history: HashMap<String, Vec<Value>>,
    live: bool,
    busy: bool,
    light: bool,
    chart: bool,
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
        self.mode_panel = false;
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
                        this.live = true;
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
        if self.shell.save().is_err() {
            self.issue = Some("窗口设置未能保存");
        }
    }
    fn start_shell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = windows_shell::topmost(window, self.shell.topmost);
        if self.shell.locked {
            let _ = windows_shell::set_resizable(window, false);
        }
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
                                    if deck.live {
                                        deck.request_refresh(cx);
                                    } else {
                                        let _ = windows_shell::restore(window);
                                    }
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
            Err(err) => self.issue = Some(err),
        }
        if !self.smoke {
            let executor = cx.background_executor().clone();
            cx.spawn(async move |this, cx| {
                loop {
                    executor.timer(Duration::from_secs(300)).await;
                    if this
                        .update(cx, |deck, cx| {
                            if deck.live {
                                deck.request_refresh(cx);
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
    }
    fn ink(&self) -> Rgba {
        if self.light {
            rgb(0x151d2c)
        } else {
            rgb(0xf4f4f5)
        }
    }
    fn panel(&self) -> Rgba {
        if self.light {
            rgba(0xf9fafcd1)
        } else {
            rgba(0x111215d1)
        }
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
    fn meter(&self, m: &Meter) -> Div {
        let tone = if m.remaining < 15. {
            rgb(0xff6568)
        } else if m.remaining < 40. {
            rgb(0xeab308)
        } else {
            self.green()
        };
        let reset = m
            .reset_at
            .map(|t| {
                let min = t.saturating_sub(now()) / 60_000;
                format!(" · {}h {:02}m 重置", min / 60, min % 60)
            })
            .unwrap_or_default();
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(format!("{}{reset}", m.label))
                    .child(format!("{:.0}%", m.remaining)),
            )
            .child(
                div().h(px(5.)).rounded(px(3.)).bg(self.track()).child(
                    div()
                        .w(relative(m.remaining as f32 / 100.))
                        .h_full()
                        .rounded(px(3.))
                        .bg(tone),
                ),
            )
    }
    fn chart(&self, m: &Meter) -> impl IntoElement {
        self.balance_plot(model::balance_runs(&self.snapshot, m))
    }
    fn balance_plot(&self, series: Vec<Vec<(f32, f32)>>) -> impl IntoElement {
        let tone = self.green();
        canvas(
            |_, _, _| (),
            move |bounds: Bounds<Pixels>, _, window: &mut Window, _| {
                for run in &series {
                    let mut points = run.iter().map(|&(x, y)| {
                        point(
                            bounds.origin.x + bounds.size.width * x,
                            bounds.origin.y + bounds.size.height * (1. - y),
                        )
                    });
                    let Some(first) = points.next() else { continue };
                    let mut path = PathBuilder::stroke(px(1.5));
                    path.move_to(first);
                    for p in points {
                        path.line_to(p)
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, tone);
                    }
                }
            },
        )
        .w_full()
        .h(px(58.))
    }
    fn rate_chart(&self, plot: Arc<RatePlot>) -> impl IntoElement {
        let scale = format!("消耗 · 0–{} % / h", plot.max);
        let tone = self.green();
        let guide_color = if self.light {
            rgba(0xa06e2cbf)
        } else {
            rgba(0xe5bd72b0)
        };
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(div().text_size(px(11.)).child(scale))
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
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(12.))
            .border_1()
            .border_color(self.track())
            .bg(self.panel())
            .child(div().text_size(px(15.)).child(title.to_owned()))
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
                cx.quit();
            });
        }
        let codex = &self.snapshot["providers"]["codex"];
        let glm = &self.snapshot["providers"]["glm"];
        let mut cd = self.card("Codex");
        if let Some(s) = codex["error"].as_str() {
            cd = cd.child(s.to_owned());
        }
        for m in model::meters(&codex["data"]) {
            cd = cd.child(self.meter(&m));
            if self.chart
                && self.snapshot["history"]
                    .as_array()
                    .is_some_and(|h| !h.is_empty())
            {
                cd = cd.child(self.chart(&m));
                if let Some(plot) = self
                    .plots
                    .iter()
                    .find(|p| Some(p.id.as_str()) == m.id.as_deref())
                {
                    if !plot.rates.is_empty() || !plot.guide.is_empty() {
                        cd = cd.child(self.rate_chart(plot.clone()));
                    }
                }
            }
        }
        if let Some(n) = codex["data"]["credits"].as_f64() {
            cd = cd.child(format!("重置额度 {n}"));
        }
        if let Some(n) = self.snapshot["historyNotice"].as_str() {
            cd = cd.child(n.to_owned());
        }
        let mut gl = self.card("GLM Coding Plan");
        if let Some(s) = glm["error"].as_str() {
            gl = gl.child(s.to_owned());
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
        for other in glm["data"]["others"].as_array().into_iter().flatten() {
            if let (Some(label), Some(a), Some(total)) = (
                other["label"].as_str(),
                other["current"].as_f64(),
                other["total"].as_f64(),
            ) {
                gl = gl.child(format!("{label} · {a} / {total}"));
            }
        }
        let custom: Vec<_> = self
            .suppliers
            .iter()
            .map(|item| {
                let name = item.meta["name"].as_str().unwrap_or("自定义供应商");
                let mut card = self.card(name);
                if let Some(e) = item.provider["error"].as_str() {
                    card = card.child(e.to_owned());
                }
                for m in model::meters(&item.provider["data"]) {
                    card = card.child(self.meter(&m));
                    if self.chart && item.meta["display"]["balance"] == true {
                        if let Some(history) = item.meta["id"]
                            .as_str()
                            .and_then(|id| self.extra_history.get(id))
                        {
                            let runs = model::balance_history(history, &m);
                            if !runs.is_empty() {
                                card = card.child(self.balance_plot(runs));
                            }
                        }
                    }
                }
                card
            })
            .collect();
        let action = |id: &'static str, text: &'static str| {
            div()
                .id(id)
                .p(px(5.))
                .rounded(px(5.))
                .bg(self.track())
                .child(text)
        };
        let mode_choices = self.mode_panel.then(|| {
            div()
                .flex()
                .flex_wrap()
                .gap(px(4.))
                .p(px(5.))
                .rounded(px(7.))
                .bg(self.panel())
                .children(Mode::ALL.map(|mode| {
                    action(mode.key(), mode.label())
                        .when(self.mode == mode, |el| el.text_color(self.green()))
                        .on_click(cx.listener(move |s, _, _, cx| s.change_mode(mode, cx)))
                }))
        });
        div()
            .id("quota-deck-scroll")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(10.))
            .text_size(px(13.))
            .text_color(self.ink())
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(6.))
                    .p(px(5.))
                    .rounded(px(7.))
                    .bg(self.panel())
                    .child(
                        div()
                            .flex_1()
                            .child(if self.live {
                                "Quota Deck"
                            } else {
                                "Quota Deck · 演示"
                            })
                            .when(!self.shell.locked, |el| {
                                el.window_control_area(WindowControlArea::Drag)
                            }),
                    )
                    .child(
                        action("theme", if self.light { "深色" } else { "浅色" }).on_click(
                            cx.listener(|s, _, _, cx| {
                                s.light = !s.light;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        action(
                            "chart",
                            if self.chart {
                                "隐藏图表"
                            } else {
                                "显示图表"
                            },
                        )
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.chart = !s.chart;
                            if s.chart {
                                s.rebuild_forecast(cx);
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        action(
                            "refresh",
                            if self.busy {
                                "刷新中"
                            } else if self.live {
                                "刷新"
                            } else {
                                "连接"
                            },
                        )
                        .on_click(cx.listener(Self::refresh)),
                    )
                    .child(
                        action("forecast", "预测").on_click(cx.listener(|s, _, _, cx| {
                            s.mode_panel = !s.mode_panel;
                            cx.notify();
                        })),
                    )
                    .child(
                        action(
                            "pin",
                            if self.shell.topmost {
                                "取消置顶"
                            } else {
                                "置顶"
                            },
                        )
                        .on_click(cx.listener(|deck, _, window, cx| {
                            let next = !deck.shell.topmost;
                            if windows_shell::topmost(window, next) {
                                deck.shell.topmost = next;
                                deck.save_shell();
                            } else {
                                deck.issue = Some("无法切换置顶");
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        action(
                            "lock",
                            if self.shell.locked {
                                "解锁"
                            } else {
                                "锁定"
                            },
                        )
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
                        action(
                            "hide",
                            if self.tray.is_some() {
                                "隐藏"
                            } else {
                                "退出"
                            },
                        )
                        .on_click(cx.listener(|deck, _, window, cx| {
                            if deck.tray.is_none() || !windows_shell::hide(window) {
                                cx.quit();
                            }
                        })),
                    ),
            )
            .children(mode_choices)
            .children(self.issue)
            .child(cd)
            .child(gl)
            .children(custom)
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
                    let mut view = Deck {
                        snapshot: Arc::new(model::demo(now())),
                        mode,
                        mode_panel: false,
                        forecast_revision: 0,
                        plots: Vec::new(),
                        runtime: None,
                        shell: if smoke {
                            windows_shell::Preferences::default()
                        } else {
                            windows_shell::Preferences::load()
                        },
                        tray: None,
                        extras: Arc::new(ExtraService::default()),
                        suppliers: vec![],
                        extra_history: HashMap::new(),
                        live: false,
                        busy: false,
                        light: false,
                        chart: true,
                        smoke,
                        issue: None,
                    };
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
