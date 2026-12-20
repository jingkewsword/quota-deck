use super::*;
mod providers;
mod early_reset;
pub(super) use early_reset::EarlyResetForm;
pub(super) use providers::ProviderForm;
use gpui_kit::component::{checkbox::Checkbox, input::{Input, InputContentType}, scroll::ScrollableElement};

impl Deck {
    fn setting_row(&self, label: &'static str, values: Div) -> Div {
        div()
            .flex()
            .flex_col()
            .items_start().w_full().flex_none()
            .gap(px(5.))
            .py(px(3.))
            .child(div().text_size(px(12.)).text_color(self.muted()).child(label))
            .child(values.w_full().flex().flex_wrap().gap(px(4.)))
    }
    fn chart_choices(&self, key: &'static str, label: &'static str, current: u16,
        choices: &'static [(u16,&'static str)], change: fn(&mut windows_shell::Preferences,u16), cx: &mut Context<Self>) -> Div {
        self.setting_row(label, div().children(choices.iter().map(|&(value, text)| {
            self.setting_button(SharedString::from(format!("{key}-{value}")), text, current == value)
                .on_click(cx.listener(move |deck, _, window, cx| {
                    change(&mut deck.shell, value);
                    deck.rebuild_analysis(cx);
                    deck.save_shell();
                    window.refresh();
                    cx.notify();
                }))
        })))
    }

    fn numeric_setting(&self, key: &'static str, label: String, current: u16,
        bounds: (u16, u16), presets: &[(u16, &'static str)],
        change: fn(&mut windows_shell::Preferences, u16), cx: &mut Context<Self>) -> Div {
        let choices = [(current.saturating_sub(1).max(bounds.0), "−"),
                       ((current + 1).min(bounds.1), "+")];
        let buttons = choices.into_iter().chain(presets.iter().copied()).enumerate().map(|(i, (value, text))| {
            self.setting_button(SharedString::from(format!("{key}-{i}")), text, i >= 2 && value == current)
                .on_click(cx.listener(move |deck, _, window, cx| {
                    if current == value { return; }
                    change(&mut deck.shell, value);
                    if key == "font" {
                        deck.auto_fit_pending = true;
                    } else {
                        deck.dismiss_chart_hover(cx);
                        deck.rebuild_analysis(cx);
                    }
                    deck.save_shell();
                    window.refresh();
                    cx.notify();
                }))
        });
        div().flex_none().flex().flex_col().gap(px(5.)).py(px(3.))
            .child(div().text_size(px(12.)).text_color(self.muted()).child(label))
            .child(div().w_full().flex().flex_wrap().gap(px(4.)).children(buttons))
    }

    fn settings(&self, main: AnyWindowHandle, cx: &mut Context<Self>) -> Div {
        let theme = div().children(
            [("theme-dark", "深色", Some(false)), ("theme-light", "浅色", Some(true)), ("theme-system", "跟随系统", None)]
                .into_iter()
                .map(|(id, label, light)| {
                    self.setting_button(id, label, (!self.shell.follow_system).then_some(self.light) == light)
                        .on_click(cx.listener(move |s, _, settings, cx| {
                            s.shell.follow_system = light.is_none();
                            s.light = light.unwrap_or_else(|| ThemeMode::from(settings.appearance()) == ThemeMode::Light);
                            apply_theme(s.light, cx);
                            cx.refresh_windows();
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
                            deck.rebuild_analysis(cx);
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
        let balance = Checkbox::new("balance-forecast").label("余额预测线")
            .checked(self.show_balance_forecast)
            .on_click(cx.listener(|s, checked, settings, cx| {
                s.show_balance_forecast = *checked;
                s.save_shell();
                settings.refresh();
                cx.notify();
            }));
        let backfill = Checkbox::new("balance-backfill").label("回溯到 100%")
            .checked(self.shell.balance_backfill)
            .on_click(cx.listener(|s, checked, settings, cx| {
                s.shell.balance_backfill = *checked;
                s.save_shell(); settings.refresh(); cx.notify();
            }));
        let daily_mode = div().children(DailyUsageMode::ALL.into_iter().enumerate().map(|(index, (mode, label))| {
            self.setting_button(SharedString::from(format!("daily-use-{index}")), label, self.shell.daily_usage_mode == mode)
                .on_click(cx.listener(move |deck, _, settings, cx| {
                    deck.shell.daily_usage_mode = mode;
                    deck.save_shell(); settings.refresh(); cx.notify();
                }))
        }));
        let last_week = div().child(self.setting_button("previous-week", "打开上周用量与导出", false)
            .on_click(cx.listener(|deck, _, settings, cx| deck.open_weekly_report(settings, cx))));
        let consumption = div().children(sizes.into_iter().enumerate().map(|(index, (label, height))| {
            let selected = height.map_or(!self.shell.rate_chart, |h| self.shell.rate_chart && self.shell.rate_height == h);
            self.setting_button(SharedString::from(format!("rate-size-{index}")), label, selected)
                .on_click(cx.listener(move |s, _, settings, cx| {
                    s.shell.rate_chart = height.is_some();
                    if let Some(height) = height { s.shell.rate_height = height; }
                    s.rebuild_analysis(cx);
                    s.save_shell(); settings.refresh(); cx.notify();
                }))
        }));
        let forecast = div().children(Mode::ALL.into_iter().map(|mode| {
            self.setting_button(mode.key(), mode.label(), self.mode == mode)
                .on_click(cx.listener(move |deck, _, settings, cx| {
                    deck.change_mode(mode, cx);
                    settings.refresh();
                }))
        }));
        let rate_guide = Checkbox::new("rate-guide").label("自定义供应商推荐线")
                .checked(self.shell.show_recommended)
                .on_click(cx.listener(|s, checked, settings, cx| {
                    s.shell.show_recommended = *checked;
                    s.save_shell(); settings.refresh(); cx.notify();
                }));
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
        let page = self.shell.settings_page.min(3);
        let tabs = div().flex().flex_wrap().gap(px(5.)).children(
            ["通用","图表","供应商","关于"].into_iter().enumerate().map(|(i,title)| {
                self.setting_button(SharedString::from(format!("tab-{i}")), title, page == i)
                    .on_click(cx.listener(move |deck, _, window, cx| {
                        deck.shell.settings_page = i;
                        deck.save_shell();
                        window.refresh();
                        cx.notify();
                    }))
            }));
        let body = match page {
            0 => self.card("通用")
                .child(self.setting_row("主题", theme))
                .child(self.numeric_setting("font", format!("挂件字号 · {} px", self.shell.font_size),
                    self.shell.font_size, (10, 28), &[(13,"小"),(15,"中"),(17,"大")], |p,v| p.font_size=v, cx))
                .child(self.setting_row("卡片不透明度", opacity))
                .child(self.setting_row("刷新间隔", interval))
                .child(self.setting_row("窗口", desktop))
                .child(self.setting_row("状态栏", footer_mode)),
            1 => {
                let w = self.shell.weighted;
                let lookback = w.forecast_hours.map_or_else(|| "自动".to_string(), |v| format!("{v} 小时"));
                let mut options = self.card("图表")
                    .child(self.numeric_setting("gap", format!("离线判定 · 采样间隔的 {:.1} 倍", w.gap_factor),
                        (w.gap_factor * 10.).round() as u16, (10, 50), &[(15,"1.5 倍"),(20,"2 倍"),(30,"3 倍")],
                        |p,v| p.weighted.gap_factor=f64::from(v)/10., cx))
                    .child(self.setting_row("余额趋势图", charts))
                    .child(balance).child(backfill)
                    .child(self.numeric_setting("lookback", format!("余额预测回看 · {lookback}"),
                        w.forecast_hours.unwrap_or(0), (0, 168),
                        &[(0,"自动"),(1,"1 小时"),(6,"6 小时"),(24,"1 天"),(72,"3 天"),(168,"7 天")],
                        |p,v| p.weighted.forecast_hours=(v != 0).then_some(v), cx))
                    .child(self.setting_row("消耗速率", consumption))
                    .child(self.numeric_setting("radius", format!("速率统计半径 · {} 分钟", w.rate_radius),
                        w.rate_radius, (1, 180), &[(10,"10 分钟"),(30,"30 分钟"),(60,"1 小时"),(180,"3 小时")],
                        |p,v| p.weighted.rate_radius=v, cx))
                    .child(self.chart_choices("smooth","蓝线平滑",self.shell.smooth_minutes,
                        &[(0,"关闭"),(10,"10 分钟"),(20,"20 分钟"),(60,"60 分钟")],
                        |p,v| p.smooth_minutes=v,cx))
                    .child(self.setting_row("Codex 消耗预测", forecast));
                if matches!(self.mode, Mode::Advanced | Mode::Adaptive) {
                    options = options
                            .child(self.chart_choices("days","历史回看",w.history_days.into(),
                                &[(7,"7 天"),(14,"14 天"),(28,"28 天")],|p,v|p.weighted.history_days=v as u8,cx))
                            .child(self.chart_choices("sigma","时段平滑半径",w.sigma_minutes,
                                &[(30,"30 分钟"),(90,"90 分钟"),(180,"180 分钟")],|p,v|p.weighted.sigma_minutes=v,cx))
                            .child(self.chart_choices("decay","权重半衰期",w.half_life_days as u16,
                                &[(1,"1 天"),(3,"3 天"),(7,"7 天")],|p,v|p.weighted.half_life_days=f64::from(v),cx));
                    if self.mode == Mode::Adaptive {
                        options = options
                            .child(self.chart_choices("rush", "临期平顶时长", w.deadline_minutes,
                                &[(30,"30 分钟"),(60,"1 小时"),(120,"2 小时")], |p,v| p.weighted.deadline_minutes=v,cx))
                            .child(Checkbox::new("credit-deadline").label("周额度优先在重置券到期前用完")
                                .checked(w.credit_deadline)
                                .on_click(cx.listener(|deck, checked, window, cx| {
                                    deck.shell.weighted.credit_deadline=*checked;
                                    deck.rebuild_analysis(cx);
                                    deck.save_shell();
                                    window.refresh(); cx.notify();
                                })));
                    }
                }
                options.child(rate_guide)
                    .child(self.setting_row("Codex 每日消耗量", daily_mode))
                    .child(self.setting_row("Codex 历史视图", last_week))
                    .child(self.setting_button("chart-defaults", "重置计算参数",false)
                        .on_click(cx.listener(|deck, _, window,cx| {
                            deck.shell.weighted = Default::default();
                            deck.shell.smooth_minutes = quota_model::rate::DEFAULT_SMOOTH_MINUTES;
                            deck.rebuild_analysis(cx);
                            deck.save_shell();
                            window.refresh(); cx.notify();
                        })))
            }
            2 => {
                let mut status = self.card("最近查询");
                let sources = [("Codex",&self.snapshot["providers"]["codex"]),
                               ("GLM",&self.snapshot["providers"]["glm"])];
                for (name,p) in sources.into_iter().chain(self.suppliers.iter().filter_map(|s|
                    Some((s.meta["name"].as_str()?, &s.provider)))) {
                    let stamp = p["dataAt"].as_u64().and_then(chart_parity::local_reset_label).unwrap_or_default();
                    let note = p["error"].as_str().unwrap_or_else(|| if stamp.is_empty() { "等待查询" } else { "已更新" });
                    status = status.child(div().text_size(px(12.)).child(format!("{name}  {stamp}  {note}")));
                }
                status
            }
            _ => self.card("关于").child(format!("Quota Deck · GPUI {}",env!("CARGO_PKG_VERSION")))
                .child("Windows x64 · MIT").child("Shift + F10 打开设置"),
        };
        div().flex_none().flex().flex_col().gap(px(12.)).child(tabs).child(body)
    }
}

pub(super) struct SettingsPanel {
    pub(super) deck: WeakEntity<Deck>,
    pub(super) main: AnyWindowHandle,
    pub(super) extras: Arc<ExtraService>,
    pub(super) key: Entity<InputState>,
    pub(super) form: ProviderForm,
    pub(super) early: EarlyResetForm,
    pub(super) sources: Vec<Value>,
    pub(super) selected: Option<String>,
    pub(super) review: Option<Value>,
    pub(super) status: String,
    pub(super) pending: bool,
    pub(super) runtime: Option<tokio::runtime::Runtime>,
    pub(super) fixture: bool,
}
#[derive(Clone, Copy)]
enum SupplierAction { Inspect, Authorize, Test, Revoke }

impl SettingsPanel {
    fn select_supplier(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending { return; }
        self.form.reset_editor(window,cx);
        self.selected = Some(id);
        self.review = None;
        self.status.clear();
        self.key.update(cx, |key, cx| key.set_value("", window, cx));
        cx.notify();
    }
    fn supplier_action(&mut self, action: SupplierAction, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending { return; }
        let Some(id) = self.selected.clone() else { return };
        let Some(source) = self.sources.iter().find(|source| source["id"] == id).cloned() else { return };
        let Some(revision) = source["revision"].as_str().map(str::to_owned) else { return };
        let binding = self.review.as_ref().and_then(|r| r["binding"].as_str()).map(str::to_owned);
        if matches!(action, SupplierAction::Authorize) && binding.is_none() { return; }
        if matches!(action, SupplierAction::Inspect) {
            self.review = None;
            self.key.update(cx, |key, cx| key.set_value("", window, cx));
        }
        let key = if matches!(action, SupplierAction::Authorize) {
            let value = self.key.read(cx).value().to_string();
            self.key.update(cx, |key, cx| key.set_value("", window, cx));
            Some(value)
        } else { None };
        if self.fixture {
            match action {
                SupplierAction::Inspect => {
                    let header = self.form.fixture_header(&id);
                    self.status = format!("合成测试 · {} · {header} · 192.0.2.1 · 不发起网络请求",source["url"].as_str().unwrap_or_default());
                    self.review = Some(serde_json::json!({"source":source,"header":header,"addresses":["192.0.2.1"],"binding":"synthetic-binding"}));
                }
                SupplierAction::Authorize if key.as_deref().is_some_and(|s| !s.is_empty()) => {
                    if let Some(source) = self.sources.iter_mut().find(|source| source["id"] == id) { source["saved"] = true.into(); }
                    self.review = None; self.status = "合成授权成功".into();
                }
                SupplierAction::Authorize => self.status = "请输入 API Key".into(),
                SupplierAction::Test => self.status = if source["saved"] == true { "合成连接成功" } else { "尚未授权" }.into(),
                SupplierAction::Revoke => {
                    if let Some(source) = self.sources.iter_mut().find(|source| source["id"] == id) { source["saved"] = false.into(); }
                    self.review = None; self.status = "合成授权已撤销".into();
                }
            }
            cx.notify(); return;
        }
        let path = match profile() { Ok(path) => path, Err(error) => { self.status = error.into(); cx.notify(); return; } };
        let Some(runtime) = &self.runtime else { self.status = "无法启动供应商服务".into(); cx.notify(); return };
        let service = self.extras.clone();
        self.pending = true;
        self.status = "处理中…".into();
        let lease = self.deck.upgrade().and_then(|d| d.read(cx).collector.active());
        if matches!(action, SupplierAction::Test) && lease.is_none() {
            self.status = "只读跟随中，请在采集端测试连接".into();
            self.pending = false;
            cx.notify();
            return;
        }
        let changed_id = id.clone();
        let task = runtime.spawn(async move {
            let result: Result<(Option<Value>, &'static str), &'static str> = match action {
                SupplierAction::Inspect => service.inspect(&path, &id).await.and_then(|review| {
                    if review["source"]["revision"].as_str() != Some(revision.as_str()) {
                        return Err("供应商配置已变化，请重新打开设置");
                    }
                    Ok((Some(review), "请核对目标后输入 Key 并授权"))
                }),
                SupplierAction::Authorize => service.authorize(&path, &id, &revision, binding.as_deref().unwrap_or(""), key.unwrap_or_default()).await.map(|()| (None, "授权已保存")),
                SupplierAction::Test => {
                    let _lease = lease;
                    service.refresh(&path, &id, &revision).await.map(|_| (None, "连接成功"))
                },
                SupplierAction::Revoke => service.revoke(&id).await.map(|()| (None, "已撤销授权并忘记 Key")),
            };
            let sources = service.list(&path);
            (result, sources)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |panel, cx| {
                panel.pending = false;
                match result {
                    Ok((Ok((review, message)), sources)) => {
                        panel.review = review;
                        panel.status = if let Some(review) = &panel.review {
                            format!("{} · {} · {}{}", review["source"]["url"].as_str().unwrap_or(""),
                                review["header"].as_str().unwrap_or(""),
                                review["addresses"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")).unwrap_or_default(),
                                if review["private"] == true { "（含私有地址）" } else { "" })
                        } else { message.into() };
                        if let Ok(sources) = sources { panel.sources = sources; }
                        if matches!(action, SupplierAction::Authorize | SupplierAction::Revoke) {
                            if let Some(deck) = panel.deck.upgrade() { deck.update(cx, |deck, cx| deck.invalidate_supplier(&changed_id, cx)); }
                        }
                    }
                    Ok((Err(error), sources)) => {
                        if let Ok(sources) = sources {
                            if panel.selected.as_ref().is_some_and(|id| !sources.iter().any(|source| source["id"].as_str() == Some(id.as_str()))) {
                                panel.selected = None;
                            }
                            panel.sources = sources;
                        }
                        panel.review = None;
                        panel.status = error.into();
                    }
                    Err(_) => { panel.review = None; panel.status = "供应商操作中止".into(); }
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }
}
impl Render for SettingsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let main = self.main;
        let Some(deck) = self.deck.upgrade() else {
            return div().id("quota-deck-settings").child("Quota Deck 未运行");
        };
        let (card, bg, panel_bg, line, muted, ink, accent, show_sources) = deck.update(cx, |deck, cx| {
            (deck.settings(main, cx),
             if deck.light { rgb(0xf0f3f6) } else { rgb(0x181b22) },
             if deck.light { rgb(0xffffff) } else { rgb(0x20242b) },
             if deck.light { rgb(0xd9dfe5) } else { rgb(0x383e49) },
             deck.muted(), deck.ink(), deck.green(), deck.shell.settings_page == 2)
        });
        let early = self.early_panel(panel_bg, line, muted, accent, cx);
        let show_early = deck.read(cx).shell.settings_page == 1;
        let glm = self.glm_panel(panel_bg, line, muted, accent, cx);
        let suppliers = div().flex_none().flex().flex_col().gap(px(12.)).p(px(16.))
            .rounded(px(12.)).border_1().border_color(line).bg(panel_bg)
            .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(15.)).child(if self.sources.is_empty() {"添加自定义供应商"} else {"自定义供应商"}))
            .when(!self.fixture, |el| el.child(div().text_size(px(12.)).text_color(muted)
                .child("与 Tauri 共用配置和授权。删除或撤销会同时影响两端。")))
            .when(!self.sources.is_empty(), |el| el.child(div().flex().child(
                div().id("new-supplier").role(Role::Button).aria_label("添加供应商").cursor_pointer()
                    .rounded(px(7.)).border_1().border_color(accent).text_color(accent).px(px(10.)).py(px(5.)).child("＋ 添加供应商")
                    .on_click(cx.listener(|panel,_,window,cx|{
                        if panel.pending {return}
                        panel.form.reset_editor(window,cx);
                        panel.selected=None; panel.review=None; panel.status.clear();
                        panel.key.update(cx,|key,cx| key.set_value("",window,cx));
                        cx.notify();
                    }))
            )))
            .when(!self.sources.is_empty(), |el| el.child(div().flex().flex_wrap().gap(px(6.)).children(self.sources.iter().filter_map(|source| {
                let id = source["id"].as_str()?.to_owned();
                let name = source["name"].as_str().unwrap_or("供应商");
                let state = if source["saved"] == true { "已授权" } else if source["needsReview"] == true { "需重新核对" } else { "未授权" };
                let selected = self.selected.as_deref() == Some(id.as_str());
                Some(div().id(SharedString::from(format!("supplier-{id}"))).role(Role::Button)
                    .aria_label(format!("{name} · {state}")).cursor_pointer().px(px(8.)).py(px(4.))
                    .rounded(px(7.)).border_1().border_color(if selected { accent } else { line })
                    .bg(if selected { accent.opacity(0.12) } else { bg })
                    .child(format!("{name} · {state}"))
                    .on_click(cx.listener(move |panel, _, window, cx| panel.select_supplier(id.clone(), window, cx))))
            }))))
            .when(self.selected.is_none() || self.form.editing, |el| el.child(self.new_supplier_form(line,muted,accent,cx)))
            .when(self.selected.is_some() && !self.form.editing, |el| el.child(self.manage_supplier(line,muted,cx)))
            .when_some(self.selected.clone().filter(|_| !self.form.editing && !self.form.deleting), |el, id| el
                .child(div().text_size(px(12.)).text_color(muted).child(self.sources.iter().find(|s|s["id"]==id)
                    .and_then(|s|s["url"].as_str()).unwrap_or_default().to_string()))
                .when(self.review.is_none(), |el| el.child(div().text_size(px(12.)).text_color(muted).child("先核对目标地址，再填写或更换 API Key。")))
                .when(self.review.is_some(), |el| el.child(div().text_size(px(12.)).text_color(accent).child(self.status.clone())))
                .child(Input::new(&self.key).content_type(InputContentType::Password).disabled(self.pending || self.review.is_none()))
                .child(div().flex().flex_wrap().gap(px(6.)).children([
                    ("inspect", "核对目标", SupplierAction::Inspect),
                    ("authorize", "保存并授权", SupplierAction::Authorize),
                    ("test", "测试连接", SupplierAction::Test),
                    ("revoke", "撤销并忘记 Key", SupplierAction::Revoke),
                ].into_iter().map(|(id, label, action)| {
                    let unavailable = self.pending || (matches!(action, SupplierAction::Authorize) && self.review.is_none());
                    div().id(id).role(Role::Button).aria_label(label).cursor_pointer().px(px(8.)).py(px(4.))
                    .when(unavailable, |style| style.opacity(0.45))
                    .rounded(px(7.)).border_1().border_color(line).bg(bg).child(label)
                    .on_click(cx.listener(move |panel, _, window, cx| panel.supplier_action(action, window, cx)))
                }))))
            .when(self.review.is_none() && !self.status.is_empty(), |el| el.child(div().text_size(px(12.)).text_color(ink).child(self.status.clone())));
        div().id("quota-deck-settings").size_full().flex().flex_col().bg(bg).text_color(ink)
            .child(div().flex().items_center().justify_between().px(px(18.)).py(px(13.))
                .border_b_1().border_color(line).bg(panel_bg)
                .child(div().flex_1().window_control_area(WindowControlArea::Drag)
                    .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child("Quota Deck"))
                    .child(div().text_size(px(11.)).text_color(muted).child("设置")))
                .child(div().id("close-settings").role(Role::Button).aria_label("关闭设置")
                    .cursor_pointer().px(px(10.)).py(px(4.)).rounded(px(7.))
                    .hover(move |style| style.bg(line)).child("×")
                    .on_click(|_, window, _| window.remove_window())))
            .child(div().id("settings-scroll").flex_1().min_h(px(0.))
                .flex().flex_col().gap(px(14.)).p(px(16.)).child(card).when(show_early, |el| el.child(early)).when(show_sources, |el| el.child(glm).child(suppliers)).overflow_y_scrollbar())
            .child(div().flex_none().px(px(18.)).py(px(6.)).border_t_1().border_color(line)
                .bg(panel_bg).text_size(px(11.)).text_color(muted).child("滚动查看其他设置  ↕"))
    }
}
