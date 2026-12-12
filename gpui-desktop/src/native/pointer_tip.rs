//! Place readouts in window coordinates, independent of card scrolling and chart height.
use gpui_kit::*;

pub(super) fn bubble(pointer: Point<Pixels>, text: String, light: bool) -> impl IntoElement {
    // Keep the pointer clear even when the measured bubble flips to the other side.
    let target = Bounds::new(pointer - point(px(10.), px(12.)), size(px(20.), px(24.)));
    anchored()
        .attach(target, Anchor::TopRight)
        .anchor(Anchor::BottomLeft)
        .snap_to_window_with_margin(px(4.))
        .child(
            div()
                .rounded(px(6.))
                .px(px(7.))
                .py(px(4.))
                .text_size(px(11.))
                .line_height(px(16.))
                .whitespace_nowrap()
                .bg(if light { rgba(0xf6f7f9fa) } else { rgba(0x252a32fa) })
                .text_color(if light { rgb(0x202630) } else { rgb(0xf0f2f7) })
                .child(text),
        )
}

// Keep GPUI's show delay and dismissal for controls. Its default tooltip snapshots
// the pointer at open, so position the content against the live pointer instead.
struct Hint(String, bool);

impl Render for Hint {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        bubble(window.mouse_position(), self.0.clone(), self.1)
    }
}

pub(super) trait PointerHint {
    fn pointer_hint(self, text: impl Into<String>, light: bool) -> Self;
}

impl PointerHint for Stateful<Div> {
    fn pointer_hint(self, text: impl Into<String>, light: bool) -> Self {
        let text = text.into();
        self.tooltip(move |_, cx| cx.new(|_| Hint(text.clone(), light)).into())
            .on_mouse_move(|_, window, _| window.refresh())
    }
}
