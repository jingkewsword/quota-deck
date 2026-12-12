//! GPUI form state only. The shared service validates and writes source metadata.
use super::*;
use quota_deck_core::{
    credentials,
    extra_service::{AuthHeader, SupplierDraft},
};

pub(in crate::native) struct ProviderForm {
    name: Entity<InputState>,
    url: Entity<InputState>,
    used: Entity<InputState>,
    limit: Entity<InputState>,
    reset: Entity<InputState>,
    hours: Entity<InputState>,
    header: AuthHeader,
    chart: bool,
    glm_key: Entity<InputState>,
    glm_status: String,
    glm_env: bool,
}

fn field(window: &mut Window, cx: &mut App, hint: &'static str) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).placeholder(hint))
}

impl ProviderForm {
    pub(in crate::native) fn new(window: &mut Window, cx: &mut App, fixture: bool) -> Self {
        let glm_env = !fixture && quota_deck_core::providers::env_glm().is_some();
        let glm_status = if fixture {
            "合成测试 · 不保存凭据"
        } else if glm_env {
            "正在使用环境变量 GLM_API_KEY，优先于本机凭据"
        } else {
            match credentials::get(credentials::GLM_TARGET) {
                Ok(Some(_)) => "已保存到 Windows 凭据管理器，可在下方更换",
                Ok(None) => "使用 open.bigmodel.cn 的 API Key",
                Err(_) => "无法读取 Windows 凭据状态",
            }
        };
        Self {
            name: field(window, cx, "例如 My Provider"),
            url: field(window, cx, "https://api.example.com/quota"),
            used: field(window, cx, "data.used_percent 或 data.used"),
            limit: field(window, cx, "百分比留空，计数填 data.total"),
            reset: field(window, cx, "data.reset_at"),
            hours: field(window, cx, "5 或 168"),
            header: AuthHeader::Bearer,
            chart: false,
            glm_key: cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .placeholder("输入 GLM API Key")
            }),
            glm_status: glm_status.into(),
            glm_env,
        }
    }
    fn draft(&self, cx: &App) -> SupplierDraft {
        let value = |input: &Entity<InputState>| input.read(cx).value().to_string();
        SupplierDraft {
            name: value(&self.name),
            url: value(&self.url),
            used: value(&self.used),
            limit: value(&self.limit),
            header: self.header,
            reset: if self.chart {
                value(&self.reset)
            } else {
                String::new()
            },
            hours: if self.chart {
                value(&self.hours)
            } else {
                String::new()
            },
        }
    }
}

impl SettingsPanel {
    fn add_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let draft = self.form.draft(cx);
        if self.form.chart && (draft.hours.trim().is_empty() || draft.reset.trim().is_empty()) {
            self.status = "请填写周期和重置时间字段，或关闭周期图表".into();
            cx.notify();
            return;
        }
        let added = if self.fixture {
            draft.preview()
        } else {
            profile().and_then(|path| self.extras.add_source(&path, &draft))
        };
        match added {
            Ok(meta) => {
                let id = meta["id"].as_str().unwrap().to_owned();
                self.sources.push(meta);
                self.select_supplier(id, window, cx);
                for input in [
                    &self.form.name,
                    &self.form.url,
                    &self.form.used,
                    &self.form.limit,
                    &self.form.reset,
                    &self.form.hours,
                ] {
                    input.update(cx, |state, cx| state.set_value("", window, cx));
                }
                self.form.chart = false;
                self.form.header = AuthHeader::Bearer;
                self.status = "已添加配置，尚未授权。请点击「核对目标」。".into();
            }
            Err(error) => self.status = error.into(),
        }
        cx.notify();
    }

    pub(super) fn new_supplier_form(
        &self,
        line: Rgba,
        muted: Rgba,
        accent: Rgba,
        cx: &mut Context<Self>,
    ) -> Div {
        let labeled = |label: &'static str, input: &Entity<InputState>| {
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(div().text_size(px(12.)).child(label))
                .child(Input::new(input))
        };
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(muted)
                    .child("添加额度查询接口 · HTTPS GET"),
            )
            .child(labeled("供应商名称", &self.form.name))
            .child(labeled("额度接口地址（请勿填写密钥）", &self.form.url))
            .child(div().text_size(px(12.)).child("认证方式"))
            .child(
                div().flex().flex_wrap().gap(px(6.)).children(
                    [
                        ("bearer", "Bearer", AuthHeader::Bearer),
                        ("raw", "Authorization", AuthHeader::Authorization),
                        ("api-key", "X-API-Key", AuthHeader::ApiKey),
                    ]
                    .into_iter()
                    .map(|(id, label, header)| {
                        let selected = self.form.header == header;
                        div()
                            .id(id)
                            .role(Role::Button)
                            .aria_label(label)
                            .cursor_pointer()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(if selected { accent } else { line })
                            .text_size(px(12.))
                            .px(px(8.))
                            .py(px(5.))
                            .when(selected, |el| {
                                el.text_color(accent).bg(accent.opacity(0.10))
                            })
                            .child(label)
                            .on_click(cx.listener(move |panel, _, _, cx| {
                                panel.form.header = header;
                                cx.notify();
                            }))
                    }),
                ),
            )
            .child(labeled("已用字段路径", &self.form.used))
            .child(labeled("总量字段路径（可选）", &self.form.limit))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(muted)
                    .child("填写响应中的字段名。已用值为 0–100 的百分比时，总量留空。"),
            )
            .child(
                Checkbox::new("custom-chart")
                    .label("显示周期余额与消耗图")
                    .checked(self.form.chart)
                    .on_click(cx.listener(|panel, checked, _, cx| {
                        panel.form.chart = *checked;
                        cx.notify();
                    })),
            )
            .when(self.form.chart, |el| {
                el.child(labeled("重置时间字段（Unix 秒或毫秒）", &self.form.reset))
                    .child(labeled("周期小时数（1–168）", &self.form.hours))
            })
            .child(
                div().flex().child(
                    div()
                        .id("add-source")
                        .role(Role::Button)
                        .aria_label("保存供应商配置")
                        .cursor_pointer()
                        .px(px(12.))
                        .py(px(7.))
                        .rounded(px(7.))
                        .bg(accent.opacity(0.14))
                        .text_color(accent)
                        .child("保存配置，下一步核对目标")
                        .on_click(cx.listener(|panel, _, window, cx| panel.add_source(window, cx))),
                ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(muted)
                    .child("核对通过后可填写 API Key。密钥仅保存在 Windows 凭据管理器。"),
            )
    }

    fn change_glm(&mut self, forget: bool, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.form.glm_key.read(cx).value().to_string();
        self.form
            .glm_key
            .update(cx, |state, cx| state.set_value("", window, cx));
        let result = if !forget && !credentials::valid(input.trim()) {
            Err("请填写有效的 GLM API Key")
        } else if self.fixture {
            Ok("合成测试成功，未写入凭据")
        } else if forget {
            credentials::clear(credentials::GLM_TARGET)
                .map(|_| "已忘记本机 Key")
                .map_err(|_| "无法清除本机凭据")
        } else {
            credentials::set(credentials::GLM_TARGET, input.trim())
                .map(|_| "已保存到 Windows 凭据管理器")
                .map_err(|_| "无法保存本机凭据")
        };
        self.form.glm_status = match result {
            Ok(note) => {
                if !self.fixture && !self.form.glm_env {
                    if let Some(deck) = self.deck.upgrade() {
                        deck.update(cx, |deck, cx| deck.request_refresh(cx));
                    }
                }
                if self.form.glm_env {
                    format!("{note}，环境变量仍优先")
                } else {
                    note.into()
                }
            }
            Err(err) => err.into(),
        };
        cx.notify();
    }

    pub(super) fn glm_panel(
        &self,
        bg: Rgba,
        line: Rgba,
        muted: Rgba,
        accent: Rgba,
        cx: &mut Context<Self>,
    ) -> Div {
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(16.))
            .rounded(px(12.))
            .border_1()
            .border_color(line)
            .bg(bg)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(15.))
                    .child("GLM Coding Plan"),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(muted)
                    .child(self.form.glm_status.clone()),
            )
            .child(Input::new(&self.form.glm_key).content_type(InputContentType::Password))
            .child(
                div().flex().flex_wrap().gap(px(8.)).children(
                    [
                        ("glm-save", "保存或更换 Key", false),
                        ("glm-clear", "忘记本机 Key", true),
                    ]
                    .into_iter()
                    .map(|(id, label, forget)| {
                        div()
                            .id(id)
                            .role(Role::Button)
                            .aria_label(label)
                            .cursor_pointer()
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(7.))
                            .border_1()
                            .border_color(if forget { line } else { accent })
                            .text_size(px(12.))
                            .child(label)
                            .on_click(cx.listener(move |panel, _, window, cx| {
                                panel.change_glm(forget, window, cx)
                            }))
                    }),
                ),
            )
    }
}
