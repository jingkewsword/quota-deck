//! Fixed-offset announcement editor. Edits are leased to the account opened here.
use super::*;
use crate::early_reset::Announcement;

pub(in crate::native) struct EarlyResetForm {
    scope: Option<String>,
    input: Entity<InputState>,
    status: String,
}
impl EarlyResetForm {
    pub(in crate::native) fn new(deck: &WeakEntity<Deck>, window: &mut Window, cx: &mut App) -> Self {
        let (scope, text) = deck.upgrade().map(|deck| {
            let deck = deck.read(cx);
            (deck.display_scope.clone(), deck.early_reset(now()).map(|a| a.text.clone()).unwrap_or_default())
        }).unwrap_or_default();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("2027-01-02T08:00:00-08:00"));
        input.update(cx, |s, cx| s.set_value(text, window, cx));
        Self { scope, input, status: String::new() }
    }
}
impl SettingsPanel {
    fn change_early_reset(&mut self, remove: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(deck) = self.deck.upgrade() else { return; };
        let at = now();
        let announcement = if remove { None } else {
            match Announcement::parse(&self.early.input.read(cx).value(), at) {
                Ok(entry) => Some(entry),
                Err(error) => { self.early.status = error.into(); cx.notify(); return; }
            }
        };
        let scope = self.early.scope.clone();
        let result = deck.update(cx, |deck, cx| {
            // Never save an editor opened for another login or reuse an observer's old key.
            let key = scope.as_ref().filter(|key| deck.display_scope.as_ref() == Some(*key))
                .ok_or("账号已变化或尚未取得分组，请刷新后重新打开设置")?;
            if !deck.fixture && !deck.smoke && !deck.display_owner.as_ref().is_some_and(|owner| owner.is_current()) {
                return Err("登录已变化，请刷新后重新打开设置");
            }
            let previous = deck.shell.early_resets.clone();
            deck.shell.early_resets.retain(|_, entry| entry.active(at));
            if let Some(entry) = announcement {
                deck.shell.early_resets.insert(key.clone(), entry);
            } else {
                deck.shell.early_resets.remove(key);
            }
            if !deck.fixture && !deck.smoke && deck.shell.save().is_err() {
                deck.shell.early_resets = previous;
                return Err("提前重置设置未能保存");
            }
            deck.dismiss_chart_hover(cx);
            cx.notify();
            Ok(())
        });
        self.early.status = match result {
            Ok(()) => {
                if remove { self.early.input.update(cx, |s, cx| s.set_value("", window, cx)); }
                if remove { "已移除" } else { "已保存；在所属周内用于重置前视图" }.into()
            }
            Err(error) => error.into(),
        };
        cx.refresh_windows();
        cx.notify();
    }

    pub(super) fn early_panel(&self, bg: Rgba, line: Rgba, muted: Rgba, accent: Rgba, cx: &mut Context<Self>) -> Div {
        let available = self.early.scope.is_some();
        let saved = self.deck.upgrade().and_then(|deck| deck.read(cx).early_reset(now()).cloned());
        div().flex_none().flex().flex_col().gap(px(8.)).p(px(16.)).rounded(px(12.))
            .border_1().border_color(line).bg(bg)
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Codex 提前重置"))
            .child(div().text_size(px(12.)).text_color(muted)
                .child("按公告填写日期、时间和固定 UTC 偏移。PST 固定为 -08:00；北京时间为 +08:00。"))
            .child(Input::new(&self.early.input).disabled(!available))
            .child(div().text_size(px(11.)).text_color(muted)
                .child("格式：2027-01-02T08:00:00-08:00。此输入不自动计算地区夏令时；未来周公告会保留，到所属周才裁剪视图。"))
            .when(saved.is_some(), |el| el.child(div().text_size(px(12.)).child(format!("当前公告（本地）：{}",
                saved.as_ref().and_then(|entry| chart_parity::local_reset_label(entry.at)).unwrap_or_default()))))
            .child(div().flex().gap(px(8.)).children([(false,"保存"),(true,"移除")].into_iter().map(|(remove,label)| {
                div().id(if remove {"early-reset-remove"} else {"early-reset-save"})
                    .role(Role::Button).aria_label(label).cursor_pointer().px(px(10.)).py(px(5.))
                    .border_1().border_color(accent).rounded(px(7.)).when(!available, |el| el.opacity(0.45)).child(label)
                    .on_click(cx.listener(move |panel,_,window,cx| panel.change_early_reset(remove, window, cx)))
            })))
            .child(div().text_size(px(12.)).text_color(muted).child(if available {
                self.early.status.clone()
            } else { "取得当前账号和工作区的有效历史后可设置".into() }))
    }
}
