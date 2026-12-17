//! GPUI form state only. The shared service validates and writes source metadata.
use super::*;
use quota_deck_core::{
    credentials,
    extra_service::{AuthHeader, SlotDraft, SupplierDraft},
};

pub(in crate::native) struct ProviderForm {
    name: Entity<InputState>,
    url: Entity<InputState>,
    slots: [WindowFields; 3],
    header: AuthHeader,
    allow_local: bool,
    pub(super) editing: bool,
    pub(super) deleting: bool,
    fixtures: std::collections::HashMap<String, SupplierDraft>,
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
            slots: std::array::from_fn(|i| WindowFields::new(i == 0, window, cx)),
            header: AuthHeader::Bearer,
            allow_local: false,
            editing: false,
            deleting: false,
            fixtures: if fixture {
                std::collections::HashMap::from([(
                    "fixture".into(),
                    SupplierDraft {
                        name: "合成供应商".into(),
                        url: "https://fixture.invalid/quota".into(),
                        header: AuthHeader::ApiKey,
                        primary: SlotDraft {
                            used: "data.used_percent".into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                )])
            } else {
                Default::default()
            },
            glm_key: cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .placeholder("输入 GLM API Key")
            }),
            glm_status: glm_status.into(),
            glm_env,
        }
    }

    pub(super) fn reset_editor(&mut self, window: &mut Window, cx: &mut App) {
        self.editing = false;
        self.deleting = false;
        self.load(Default::default(), window, cx);
    }
    pub(super) fn fixture_header(&self, id: &str) -> &'static str {
        match self.fixtures.get(id).map(|d| d.header) {
            Some(AuthHeader::Bearer) => "Authorization (Bearer)",
            Some(AuthHeader::Authorization) => "Authorization",
            _ => "X-API-Key",
        }
    }
    fn load(&mut self, draft: SupplierDraft, window: &mut Window, cx: &mut App) {
        self.name
            .update(cx, |s, cx| s.set_value(draft.name, window, cx));
        self.url
            .update(cx, |s, cx| s.set_value(draft.url, window, cx));
        self.header = draft.header;
        self.allow_local = draft.allow_local;
        for (fields, slot) in
            self.slots
                .iter_mut()
                .zip([Some(draft.primary), draft.weekly, draft.monthly])
        {
            fields.enabled = slot.is_some();
            let slot = slot.unwrap_or_default();
            for (input, value) in [
                (&fields.used, slot.used),
                (&fields.limit, slot.limit),
                (&fields.reset, slot.reset),
                (&fields.hours, slot.hours),
            ] {
                input.update(cx, |s, cx| s.set_value(value, window, cx));
            }
        }
    }
    fn draft(&self, cx: &App) -> SupplierDraft {
        let [primary, weekly, monthly] = &self.slots;
        SupplierDraft {
            name: self.name.read(cx).value().to_string(),
            url: self.url.read(cx).value().to_string(),
            header: self.header,
            allow_local: self.allow_local,
            primary: primary.draft(cx),
            weekly: weekly.enabled.then(|| weekly.draft(cx)),
            monthly: monthly.enabled.then(|| monthly.draft(cx)),
        }
    }
}

struct WindowFields {
    enabled: bool,
    used: Entity<InputState>,
    limit: Entity<InputState>,
    reset: Entity<InputState>,
    hours: Entity<InputState>,
}
impl WindowFields {
    fn new(enabled: bool, window: &mut Window, cx: &mut App) -> Self {
        Self {
            enabled,
            used: field(window, cx, "data.used_percent 或 data.used"),
            limit: field(window, cx, "百分比留空，计数填 data.total"),
            reset: field(window, cx, "data.reset_at"),
            hours: field(window, cx, "例如 5、168 或 720"),
        }
    }
    fn draft(&self, cx: &App) -> SlotDraft {
        let value = |input: &Entity<InputState>| input.read(cx).value().to_string();
        SlotDraft {
            used: value(&self.used),
            limit: value(&self.limit),
            reset: value(&self.reset),
            hours: value(&self.hours),
        }
    }
}

#[derive(Clone, Copy)]
enum Manage {
    Edit,
    Delete,
    Confirm,
    Cancel,
}

impl SettingsPanel {
    fn active_source(&self) -> Option<(&str, &str)> {
        let id = self.selected.as_deref()?;
        let row = self.sources.iter().find(|s| s["id"] == id)?;
        Some((id, row["revision"].as_str()?))
    }
    fn manage(&mut self, action: Manage, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let Some((id, revision)) = self.active_source() else {
            return;
        };
        let (id, revision) = (id.to_owned(), revision.to_owned());
        self.review = None;
        self.status.clear();
        self.key.update(cx, |s, cx| s.set_value("", window, cx));
        match action {
            Manage::Cancel => self.select_supplier(id, window, cx),
            Manage::Edit => {
                let result = if self.fixture {
                    self.form
                        .fixtures
                        .get(&id)
                        .cloned()
                        .ok_or("此演示来源没有可编辑的配置，请先添加供应商")
                } else {
                    profile().and_then(|path| self.extras.source_draft(&path, &id, &revision))
                };
                match result {
                    Ok(draft) => {
                        self.form.load(draft, window, cx);
                        self.form.editing = true;
                    }
                    Err(error) => self.status = error.into(),
                }
            }
            Manage::Delete => self.form.deleting = true,
            Manage::Confirm if self.form.deleting => {
                self.form.deleting = false;
                let result = if self.fixture {
                    self.form.fixtures.remove(&id);
                    Ok(())
                } else {
                    profile().and_then(|path| self.extras.delete_source(&path, &id, &revision))
                };
                match result {
                    Ok(()) => {
                        self.sources.retain(|s| s["id"] != id);
                        self.selected = None;
                        self.form.reset_editor(window, cx);
                        self.status = "已删除供应商并撤销本机授权".into();
                        self.refresh_after_edit(&id, cx);
                    }
                    Err(error) => self.status = error.into(),
                }
            }
            Manage::Confirm => return,
        }
        cx.notify();
    }
    fn refresh_after_edit(&self, id: &str, cx: &mut Context<Self>) {
        if !self.fixture {
            if let Some(deck) = self.deck.upgrade() {
                deck.update(cx, |deck, cx| deck.invalidate_supplier(id, cx));
            }
        }
    }

    pub(super) fn manage_supplier(&self, line: Rgba, muted: Rgba, cx: &mut Context<Self>) -> Div {
        let actions = if self.form.deleting {
            [
                ("cancel-delete", "取消", Manage::Cancel),
                ("confirm-delete", "确认删除并忘记 Key", Manage::Confirm),
            ]
        } else {
            [
                ("edit-source", "编辑配置", Manage::Edit),
                ("delete-source", "删除供应商", Manage::Delete),
            ]
        };
        let source = self
            .sources
            .iter()
            .find(|s| s["id"].as_str() == self.selected.as_deref());
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .when(self.form.deleting, |el| {
                el.child(div().text_color(muted).text_size(px(13.)).child(format!(
                    "删除「{}」及其本机授权？此操作无法撤销。{}",
                    source.and_then(|s| s["name"].as_str()).unwrap_or_default(),
                    source.and_then(|s| s["url"].as_str()).unwrap_or_default()
                )))
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .children(actions.into_iter().map(|(id, label, action)| {
                        div()
                            .id(id)
                            .role(Role::Button)
                            .aria_label(label)
                            .cursor_pointer()
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(7.))
                            .border_1()
                            .border_color(line)
                            .child(label)
                            .on_click(cx.listener(move |panel, _, window, cx| {
                                panel.manage(action, window, cx)
                            }))
                    })),
            )
    }

    fn save_draft(&mut self, draft: SupplierDraft) -> Result<Value, &'static str> {
        let active = self
            .active_source()
            .map(|(id, rev)| (id.to_owned(), rev.to_owned()));
        if self.fixture {
            let mut meta = draft.preview()?;
            if let Some((id, _)) = active {
                if let Some(old) = self.form.fixtures.get(&id) {
                    if old.url.trim() == draft.url.trim() && old.header == draft.header {
                        meta["saved"] = self
                            .sources
                            .iter()
                            .any(|s| s["id"] == id && s["saved"] == true)
                            .into();
                    }
                }
                meta["id"] = id.into();
            }
            self.form
                .fixtures
                .insert(meta["id"].as_str().unwrap().to_owned(), draft);
            return Ok(meta);
        }
        let path = profile()?;
        if let Some((id, revision)) = active {
            self.extras.edit_source(&path, &id, &revision, &draft)?;
            return self
                .extras
                .list(&path)?
                .into_iter()
                .find(|s| s["id"] == id)
                .ok_or("已保存，请重新打开设置查看最新配置");
        }
        self.extras.add_source(&path, &draft)
    }
    fn add_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending || self.selected.is_some() != self.form.editing {
            return;
        }
        let draft = self.form.draft(cx);
        match self.save_draft(draft) {
            Ok(meta) => {
                let id = meta["id"].as_str().unwrap().to_owned();
                let saved = meta["saved"] == true;
                if let Some(source) = self.sources.iter_mut().find(|s| s["id"] == id) {
                    *source = meta;
                    self.refresh_after_edit(&id, cx);
                } else {
                    self.sources.push(meta);
                }
                self.select_supplier(id, window, cx);
                self.status = if saved {
                    "配置已更新，原授权仍有效"
                } else {
                    "配置已保存，尚未授权。请点击「核对目标」。"
                }
                .into();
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
                    .child(if self.form.editing {
                        "编辑额度查询接口 · 更换请求目标或认证方式会清除原授权"
                    } else {
                        "添加额度查询接口 · GET"
                    }),
            )
            .child(labeled("供应商名称", &self.form.name))
            .child(
                Checkbox::new("allow-local-source")
                    .label("本机 HTTP 接口（仅回环直连）")
                    .checked(self.form.allow_local)
                    .on_click(cx.listener(|panel, checked, _, cx| {
                        panel.form.allow_local = *checked;
                        cx.notify();
                    })),
            )
            .child(labeled(
                if self.form.allow_local {
                    "本机接口（如 http://127.0.0.1:8080/usage）"
                } else {
                    "HTTPS 接口（请勿填写密钥）"
                },
                &self.form.url,
            ))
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
            .child(div().text_size(px(12.)).text_color(muted).child(
                "百分比为 0–100 时总量留空。填写周期需提供重置时间，最多 168 小时的周期可绘图。",
            ))
            .children(self.form.slots.iter().enumerate().map(|(i, fields)| {
                let (id, label) = [
                    ("primary", "主额度"),
                    ("weekly", "周额度"),
                    ("monthly", "月额度"),
                ][i];
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .when(i == 0, |el| el.child(label))
                    .when(i != 0, |el| {
                        el.child(
                            Checkbox::new(id)
                                .label(label)
                                .checked(fields.enabled)
                                .on_click(cx.listener(move |panel, checked, _, cx| {
                                    panel.form.slots[i].enabled = *checked;
                                    cx.notify();
                                })),
                        )
                    })
                    .when(fields.enabled, |el| {
                        el.child(labeled("已用字段路径", &fields.used))
                            .child(labeled("总量字段路径（可选）", &fields.limit))
                            .child(labeled(
                                "重置时间字段（可选，Unix 秒或毫秒）",
                                &fields.reset,
                            ))
                            .child(labeled("固定周期小时数（可选，1–8784）", &fields.hours))
                    })
            }))
            .when(self.form.editing, |el| {
                el.child(
                    div().flex().child(
                        div()
                            .id("cancel-edit")
                            .role(Role::Button)
                            .aria_label("取消编辑")
                            .cursor_pointer()
                            .text_color(muted)
                            .child("取消编辑")
                            .on_click(cx.listener(|panel, _, window, cx| {
                                panel.manage(Manage::Cancel, window, cx)
                            })),
                    ),
                )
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
                        .child(if self.form.editing {
                            "保存修改"
                        } else {
                            "保存配置，下一步核对目标"
                        })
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
                        deck.update(cx, |deck, cx| {
                            if let Some(lease) = deck.collector.active() { lease.forget("glm"); }
                            deck.request_refresh(cx);
                        });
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
            .when(!self.fixture, |el| {
                el.child(div().text_size(px(12.)).text_color(muted)
                    .child("与 Tauri 共用本机 Key。更换或忘记会同时影响两端。"))
            })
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
