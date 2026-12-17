//! A read-only snapshot independent of the widget's live chart selection.
use super::*;
use gpui_kit::component::scroll::ScrollableElement;

mod png;

const TITLE: &str = "Codex 上周用量";
const NOTE: &str = "按各窗口本期开始前的 168 小时统计，仅计连续采样期间的消耗。";
const GUIDE: &str = "日期按本地时间划分。条形以各窗口单日最高实耗为基准，重置后累计可超过 100%。";

struct Day {
    date: String,
    usage: String,
    rate: String,
    bar: Option<f32>,
}

struct Section {
    title: String,
    range: String,
    total: String,
    days: Vec<Day>,
}

fn local_time(time: u64) -> String {
    match (
        chart_parity::local_date_label(time),
        chart_parity::local_reset_label(time),
    ) {
        (Some(date), Some(label)) => {
            format!("{date} {}", label.split_whitespace().last().unwrap_or(""))
        }
        _ => "未知时间".into(),
    }
}

fn section(analysis: Analysis) -> Section {
    let facts = &analysis.facts;
    let span = facts.span;
    let peak = facts.daily.iter().map(|day| day.used).fold(0., f64::max);
    let days = chart_parity::day_segments(span.end, span.duration(), span.start)
        .into_iter()
        .map(|segment| {
            let usage = facts.daily.iter().find(|d| d.start_ms == segment.start_ms);
            Day {
                date: segment.label,
                usage: usage.map_or_else(|| "无记录".into(), |d| format!("{:.2}%", d.used)),
                rate: usage.map_or_else(|| "—".into(), |d| format!("{:.2}%", d.rate)),
                bar: usage.map(|d| {
                    if peak > 0. {
                        (d.used / peak) as f32
                    } else {
                        0.
                    }
                }),
            }
        })
        .collect();
    let total = if facts.daily.is_empty() {
        "暂无连续采样".into()
    } else {
        format!(
            "实耗合计 {:.2}%",
            facts.daily.iter().map(|d| d.used).sum::<f64>()
        )
    };
    let period = facts.meter.period_ms.unwrap_or_default();
    let title = if period.is_multiple_of(3_600_000) {
        format!("{} · {} 小时窗口", facts.meter.label, period / 3_600_000)
    } else {
        facts.meter.label.clone()
    };
    Section {
        title,
        range: format!("{} 至 {}", local_time(span.start), local_time(span.end)),
        total,
        days,
    }
}

impl Deck {
    pub(super) fn open_weekly_report(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let display_id = window.display(cx).map(|display| display.id());
        let pinned = self.shell.topmost;
        let light = self.light;
        let owner = cx.entity().downgrade();
        let source = owner.clone();
        let expected = Arc::downgrade(&self.dataset);
        let dataset = self.dataset.clone();
        let options = Options {
            mode: Mode::Off,
            previous: true,
            weekly_offset: None,
            weighted: self.shell.weighted,
            interval_minutes: self.shell.refresh_minutes,
            smooth_minutes: self.shell.smooth_minutes,
        };
        let at = now();
        let sections = cx.background_executor().spawn(async move {
            dataset
                .analyze(at, options)
                .into_iter()
                .map(section)
                .collect::<Vec<_>>()
        });
        App::defer(cx, move |app| {
            let bounds = Bounds::centered(display_id, size(px(570.), px(680.)), app);
            let opening = app.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    display_id,
                    window_min_size: Some(size(px(410.), px(300.))),
                    ..Default::default()
                },
                move |window, cx| {
                    window.set_window_title("Quota Deck · 上周用量周报");
                    if pinned {
                        let _ = windows_shell::topmost(window, true);
                    }
                    cx.new(|cx: &mut Context<Report>| {
                        cx.spawn(async move |view, cx| {
                            let data = sections.await;
                            let current = source
                                .read_with(cx, |deck, _| {
                                    std::sync::Weak::ptr_eq(
                                        &expected,
                                        &Arc::downgrade(&deck.dataset),
                                    )
                                })
                                .unwrap_or(false);
                            let _ = view.update(cx, |view, cx| {
                                if current {
                                    view.sections = Some(Arc::new(data));
                                } else {
                                    view.sections = Some(Arc::new(Vec::new()));
                                    view.status = "额度数据已更新，请重新打开周报。".into();
                                }
                                cx.notify();
                            });
                        })
                        .detach();
                        Report {
                            sections: None,
                            light,
                            saving: false,
                            status: String::new(),
                        }
                    })
                },
            );
            app.spawn(async move |cx| {
                if opening.await.is_err() {
                    let _ = owner.update(cx, |deck, cx| {
                        deck.issue = Some("无法打开上周用量周报");
                        cx.notify();
                    });
                }
            })
            .detach();
        });
    }
}

struct Report {
    sections: Option<Arc<Vec<Section>>>,
    light: bool,
    saving: bool,
    status: String,
}

impl Report {
    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self
            .sections
            .clone()
            .filter(|s| !s.is_empty() && !self.saving)
        else {
            return;
        };
        self.saving = true;
        self.status.clear();
        cx.notify();
        let dialog = cx.prompt_for_new_path(Path::new(""), Some("Codex-上周用量.png"));
        let executor = cx.background_executor().clone();
        cx.spawn(async move |view, cx| {
            let status = match dialog.await {
                Ok(Ok(Some(path))) => {
                    executor
                        .spawn(async move {
                            match png::save(path, &data) {
                                Ok(path) => format!("已保存到 {}", path.display()),
                                Err(error) => format!("保存失败，{error}"),
                            }
                        })
                        .await
                }
                Ok(Ok(None)) => String::new(),
                Ok(Err(error)) => format!("无法选择保存位置，{error}"),
                Err(_) => "保存对话框已中断".into(),
            };
            let _ = view.update(cx, |view, cx| {
                view.saving = false;
                view.status = status;
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for Report {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (bg, panel, ink, muted, line, accent) = if self.light {
            (0xf0f3f6, 0xffffff, 0x151d2c, 0x526174, 0xe1e7ed, 0x087853)
        } else {
            (0x181b22, 0x20242b, 0xf4f4f5, 0xb0bbca, 0x383e49, 0x56dda1)
        };
        let ready = self.sections.as_ref().is_some_and(|s| !s.is_empty()) && !self.saving;
        let button = div()
            .id("save-weekly-png")
            .role(Role::Button)
            .aria_label("保存 PNG")
            .rounded(px(8.))
            .px(px(14.))
            .py(px(8.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(if self.saving {
                "保存中…"
            } else {
                "保存 PNG"
            })
            .bg(rgb(line))
            .text_color(rgb(muted))
            .when(ready, |el| {
                el.bg(rgb(accent))
                    .text_color(rgb(panel))
                    .cursor_pointer()
                    .hover(|style| style.opacity(0.86))
                    .on_click(cx.listener(|view, _, _, cx| view.save(cx)))
            });
        let mut body = div()
            .id("weekly-scroll")
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .p(px(16.));
        if let Some(sections) = &self.sections {
            if sections.is_empty() && self.status.is_empty() {
                body = body.child("缺少有效的 Codex 窗口时间，无法定位上周。");
            }
            for section in sections.iter() {
                let number = |text: String| div().w(px(91.)).flex_none().text_right().child(text);
                let mut card = div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .p(px(16.))
                    .rounded(px(12.))
                    .bg(rgb(panel))
                    .border_1()
                    .border_color(rgb(line))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(15.))
                            .child(div().flex_1().truncate().child(section.title.clone()))
                            .child(div().text_color(rgb(accent)).child(section.total.clone())),
                    )
                    .child(
                        div()
                            .text_color(rgb(muted))
                            .text_size(px(12.))
                            .mt(px(4.))
                            .child(section.range.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .mt(px(14.))
                            .pb(px(6.))
                            .border_b_1()
                            .border_color(rgb(line))
                            .text_size(px(12.))
                            .text_color(rgb(muted))
                            .child(div().flex_1().child("日期"))
                            .child(number("实耗".into()))
                            .child(number("每小时均耗".into())),
                    );
                for day in &section.days {
                    card = card.child(
                        div()
                            .flex()
                            .items_center()
                            .h(px(32.))
                            .when(day.bar.is_none(), |el| el.text_color(rgb(muted)))
                            .child(div().w(px(58.)).child(day.date.clone()))
                            .child(div().flex_1().h(px(7.)).rounded(px(4.)).when_some(
                                day.bar,
                                |el, fraction| {
                                    el.bg(rgb(line)).child(
                                        div()
                                            .rounded(px(4.))
                                            .h_full()
                                            .w(relative(fraction))
                                            .bg(rgb(accent)),
                                    )
                                },
                            ))
                            .child(number(day.usage.clone()))
                            .child(number(day.rate.clone())),
                    );
                }
                body = body.child(card);
            }
        } else {
            body = body.child("正在汇总上周用量…");
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(bg))
            .text_color(rgb(ink))
            .text_size(px(13.))
            .child(
                div()
                    .flex_none()
                    .bg(rgb(panel))
                    .p(px(16.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(19.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(TITLE),
                            )
                            .child(button),
                    )
                    .child(
                        div()
                            .mt(px(6.))
                            .text_size(px(12.))
                            .text_color(rgb(muted))
                            .child(NOTE),
                    )
                    .when(!self.status.is_empty(), |el| {
                        el.child(div().mt(px(6.)).child(self.status.clone()))
                    }),
            )
            .child(body.overflow_y_scrollbar())
            .child(
                div()
                    .flex_none()
                    .bg(rgb(panel))
                    .px(px(16.))
                    .py(px(10.))
                    .text_size(px(11.))
                    .text_color(rgb(muted))
                    .child(GUIDE),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Dataset, Mode, Options, png, section};
    use quota_model::history::WEEK;
    use serde_json::json;

    #[test]
    fn weekly_report_preserves_measurements_gaps_and_png_destination() {
        let end = 1_800_000_000_000u64;
        let window = |reset: u64, used: u32| {
            json!({"windows": [{
                "id": "weekly", "label": "合成额度", "periodMs": WEEK,
                "resetAt": reset, "usedPercent": used
            }]})
        };
        let at = end - 3_600_000;
        let fixture = json!({
            "providers":{"codex":{"data":window(end + WEEK, 3)}},
            "history":[
                {"provider":"codex", "timestampMs": at, "data":window(end, 10)},
                {"provider":"codex", "timestampMs": at + 300_000, "data":window(end, 16)},
                {"provider":"codex", "timestampMs": end + 1, "data":window(end + WEEK, 3)}
            ]
        });
        let data = Dataset::codex(&fixture).analyze(
            end + 1,
            Options {
                mode: Mode::Off,
                previous: true,
                ..Default::default()
            },
        );
        assert_eq!(data[0].facts.span.start, end - WEEK);
        let sections: Vec<_> = data.into_iter().map(section).collect();
        assert_eq!(sections[0].total, "实耗合计 6.00%");
        assert!(sections[0].days.iter().any(|d| d.usage == "无记录"));
        assert!(sections[0].days.iter().any(|d| d.rate == "72.00%"));

        let dir = tempfile::tempdir().unwrap();
        let name = dir.path().join("周报");
        let saved = png::save(name.clone(), &sections).unwrap();
        assert_eq!(saved, name.with_extension("png"));
        let image = ::image::open(&saved).unwrap().to_rgb8();
        assert!(image.pixels().any(|pixel| pixel.0 == [8, 120, 83]));
        std::fs::write(&saved, b"keep").unwrap();
        assert!(png::save(name, &sections).is_err());
        assert_eq!(std::fs::read(&saved).unwrap(), b"keep");
    }
}
