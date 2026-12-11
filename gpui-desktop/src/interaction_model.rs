//! Pointer gesture state independent of window APIs and widget rendering.
#[derive(Default)]
pub struct WindowGesture {
    start: Option<(f32, f32)>,
    moved: bool,
    native_pending: bool,
}

impl WindowGesture {
    pub fn press(&mut self, x: f32, y: f32, locked: bool) {
        // Windows forwards the posted caption press through GPUI as a second
        // mouse-down; it must not turn a drag back into a header click.
        if self.native_pending { self.native_pending = false; return; }
        self.start = (!locked).then_some((x, y));
        self.moved = false;
    }

    pub fn movement(&mut self, x: f32, y: f32, held: bool) -> bool {
        let Some((start_x, start_y)) = self.start else { return false };
        if !held { self.start = None; return false; }
        if (x - start_x).hypot(y - start_y) <= 4. { return false; }
        self.start = None;
        self.moved = true;
        self.native_pending = true;
        true
    }

    pub fn release(&mut self) { self.start = None; self.native_pending = false; }
    pub fn moved(&self) -> bool { self.moved }
}
