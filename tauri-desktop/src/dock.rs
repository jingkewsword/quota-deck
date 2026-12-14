//! Native edge docking for the transparent main window. Geometry uses physical
//! pixels; the persisted length and the snap threshold are logical pixels.
use crate::window_layout::Rect;
use serde_json::json;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{Emitter, LogicalSize, Manager, PhysicalPosition, PhysicalSize, WebviewWindow};

type Point = (i32, i32);
type Result<T> = std::result::Result<T, &'static str>;
const SIDES: [&str; 4] = ["left", "right", "top", "bottom"];

fn inside(r: Rect, (x, y): Point) -> bool {
    x >= r.x && y >= r.y && x.abs_diff(r.x) < r.width && y.abs_diff(r.y) < r.height
}

fn snap(r: Rect, work: Rect, (x, y): Point, scale: f64) -> Option<&'static str> {
    let right = work.x + work.width as i32;
    let bottom = work.y + work.height as i32;
    let margin = (12. * scale).round() as i32;
    [
        ("left", r.x - work.x, x.abs_diff(work.x)),
        ("right", right - r.x - r.width as i32, x.abs_diff(right)),
        ("top", r.y - work.y, y.abs_diff(work.y)),
        ("bottom", bottom - r.y - r.height as i32, y.abs_diff(bottom)),
    ]
    .into_iter()
    .filter(|(_, gap, _)| *gap <= margin)
    .min_by_key(|(_, _, distance)| *distance)
    .map(|(side, _, _)| side)
}

#[derive(Clone, Copy, Debug)]
struct Geometry {
    side: &'static str,
    full: Rect,
    tab: Rect,
    logical_length: f64,
}

fn geometry(r: Rect, work: Rect, side: &'static str, length: u64, scale: f64) -> Geometry {
    let px = |n: f64| (n * scale).round() as u32;
    let vertical = matches!(side, "left" | "right");
    let mut full = r.restore(&[(work, (px(290.), px(140.)))]).unwrap_or(r);
    let width = px(if vertical { 44. } else { length as f64 }).min(work.width);
    let height = px(if vertical { length as f64 } else { 40. }).min(work.height);
    let center = |pos: i32, size: u32, extent: u32, min: i32, range: u32| {
        (pos + (size as i32 - extent as i32) / 2).clamp(min, min + (range - extent) as i32)
    };
    let (x, y) = if vertical {
        let edge = |w| {
            if side == "left" {
                work.x
            } else {
                work.x + (work.width - w) as i32
            }
        };
        full.x = edge(full.width);
        (
            edge(width),
            center(full.y, full.height, height, work.y, work.height),
        )
    } else {
        let edge = |h| {
            if side == "top" {
                work.y
            } else {
                work.y + (work.height - h) as i32
            }
        };
        full.y = edge(full.height);
        (
            center(full.x, full.width, width, work.x, work.width),
            edge(height),
        )
    };
    Geometry {
        side,
        full,
        tab: Rect {
            x,
            y,
            width,
            height,
        },
        logical_length: f64::from(if vertical { height } else { width }) / scale,
    }
}

// A resize changes the expanded rectangle, not the attachment. In particular
// a right/bottom tab must follow the new edge rather than the old origin.
fn resized(g: Geometry, live: Rect, work: Rect, length: u64, dpi: f64) -> Option<Geometry> {
    let dims = |r: Rect| (r.width, r.height);
    if dims(live) == dims(g.full)
        || dims(live) == dims(g.tab)
        || live.width < (290. * dpi).floor() as u32
        || live.height < (140. * dpi).floor() as u32
    {
        return None;
    }
    Some(geometry(live, work, g.side, length, dpi))
}

mod hover;
mod reveal;
use hover::Hover;

// WebView2 can miss pointerup during an OS move. Check the UI thread's
// native move/menu loop as well as the physical button mapped to primary.
#[cfg(windows)]
fn interacting() -> bool {
    use windows_sys::Win32::{
        System::Threading::GetCurrentThreadId,
        UI::{
            Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON},
            WindowsAndMessaging::{
                GetGUIThreadInfo, GetSystemMetrics, GUITHREADINFO, GUI_INMENUMODE, GUI_INMOVESIZE,
                GUI_POPUPMENUMODE, GUI_SYSTEMMENUMODE, SM_SWAPBUTTON,
            },
        },
    };
    let mut info = GUITHREADINFO {
        cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    let modes = GUI_INMOVESIZE | GUI_INMENUMODE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE;
    // SAFETY: tick runs on the window thread. info is a sized, writable buffer.
    unsafe {
        let primary = if GetSystemMetrics(SM_SWAPBUTTON) == 0 {
            VK_LBUTTON
        } else {
            VK_RBUTTON
        };
        GetAsyncKeyState(i32::from(primary)) < 0
            || (GetGUIThreadInfo(GetCurrentThreadId(), &mut info) != 0 && info.flags & modes != 0)
    }
}

#[cfg(target_os = "macos")]
fn interacting() -> bool {
    // WebKit may miss pointerup during a native move. Query only the current
    // mouse button state; no event tap or global keyboard monitoring.
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceButtonState(state: i32, button: u32) -> bool;
    }
    // SAFETY: combined session (0), left (0) and right (1) are valid enum values.
    unsafe { CGEventSourceButtonState(0, 0) || CGEventSourceButtonState(0, 1) }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn interacting() -> bool {
    false
}

#[derive(Default)]
struct Dock {
    saved: Option<&'static str>,
    dragging: Option<Rect>,
    attached: Option<Geometry>,
    length: u64,
    folded: bool,
    hover: Hover,
    reveal: reveal::Reveal,
    hold_until: Option<Instant>,
    collapse: reveal::Reveal,
    watching: bool,
}

#[derive(Default)]
pub(crate) struct DockState(Mutex<Dock>);

pub(crate) fn restore(w: &WebviewWindow, bytes: &[u8]) {
    if w.label() != "main" {
        return;
    }
    if let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) {
        let side = SIDES.into_iter().find(|s| value["dockEdge"] == *s);
        w.state::<DockState>().0.lock().unwrap().saved = side;
    }
}

pub(crate) fn saved_bounds(w: &WebviewWindow) -> Option<(Rect, &'static str)> {
    if w.label() != "main" {
        return None;
    }
    let g = w.state::<DockState>().0.lock().ok()?.attached?;
    Some((g.full, g.side))
}

pub(crate) fn busy(w: &WebviewWindow) -> bool {
    let state = w.state::<DockState>();
    let d = state.0.lock().unwrap();
    d.dragging.is_some() || d.attached.is_some()
}

fn bounds(w: &WebviewWindow) -> Result<Rect> {
    let p = w.outer_position().map_err(|_| "无法读取位置")?;
    let s = w.inner_size().map_err(|_| "无法读取尺寸")?;
    Ok(Rect {
        x: p.x,
        y: p.y,
        width: s.width,
        height: s.height,
    })
}

fn place(w: &WebviewWindow, r: Rect, small: bool) -> Result<()> {
    let minimum = if small { (1., 1.) } else { (290., 140.) };
    w.set_min_size(Some(LogicalSize::new(minimum.0, minimum.1)))
        .and_then(|_| w.set_size(PhysicalSize::new(r.width, r.height)))
        .and_then(|_| w.set_position(PhysicalPosition::new(r.x, r.y)))
        .map_err(|_| "无法设置窗口位置")
}

fn pointer(w: &WebviewWindow) -> Result<Point> {
    let p = w.cursor_position().map_err(|_| "无法读取指针位置")?;
    Ok((p.x.round() as i32, p.y.round() as i32))
}

fn screen(w: &WebviewWindow, point: Option<Point>) -> Result<(Rect, f64)> {
    let monitor = match point {
        Some((x, y)) => w.monitor_from_point(x.into(), y.into()),
        None => w.current_monitor(),
    }
    .ok()
    .flatten()
    .ok_or("未找到显示器")?;
    let area = monitor.work_area();
    Ok((
        Rect {
            x: area.position.x,
            y: area.position.y,
            width: area.size.width,
            height: area.size.height,
        },
        monitor.scale_factor(),
    ))
}

impl Dock {
    // Called only after the native move/resize loop and both animations settle.
    // Use the tab's monitor even if a resize grip crosses a monitor boundary.
    fn remember_resize(&mut self, w: &WebviewWindow, live: Rect) -> Result<()> {
        let Some(g) = self.attached else {
            return Ok(());
        };
        if self.folded
            || self.dragging.is_some()
            || self.collapse.serial().is_some()
            || self.reveal.serial().is_some()
            || (g.full.width == live.width && g.full.height == live.height)
            || w.is_maximized().unwrap_or(true)
            || w.is_fullscreen().unwrap_or(true)
        {
            return Ok(());
        }
        let center = (
            g.tab.x + (g.tab.width / 2) as i32,
            g.tab.y + (g.tab.height / 2) as i32,
        );
        let (work, dpi) = screen(w, Some(center)).or_else(|_| screen(w, None))?;
        if let Some(next) = resized(g, live, work, self.length, dpi) {
            if next.full != live {
                place(w, next.full, false)?;
            }
            self.attached = Some(next);
        }
        Ok(())
    }

    fn notify(&self, w: &WebviewWindow) {
        let _ = w.emit(
            "quota-dock",
            json!({
                "edge":self.attached.map(|g|g.side),
                "folded":self.folded,
                "collapse":self.collapse.serial(),
                "length":self.attached.map_or(self.length as f64,|g|g.logical_length)
            }),
        );
    }

    fn fold(&mut self, w: &WebviewWindow, now: Instant) {
        self.reveal.cancel();
        self.folded = true;
        let _ = self.collapse.start(now, 0);
        self.hover = Hover::folded(
            self.attached
                .is_some_and(|g| pointer(w).is_ok_and(|p| !inside(g.tab, p))),
        );
        self.notify(w);
    }
    fn finish_fold(&mut self, w: &WebviewWindow) -> Result<()> {
        if !w.is_visible().unwrap_or(false) || w.is_minimized().unwrap_or(true) {
            // The watcher can finish after restoration unless show/detach cancels it.
            return Ok(());
        }
        if let Some(g) = self.attached {
            place(w, g.tab, true)?;
        }
        self.collapse.cancel();
        self.notify(w);
        Ok(())
    }
    // Keep the native tab rectangle fixed until its WebView is transparent.
    // Moving the actual HWND off-edge would flash it on a neighbouring display.
    fn request_expand(&mut self, w: &WebviewWindow, hold_ms: u64) -> Result<()> {
        if !self.folded || !w.is_visible().unwrap_or(false) || w.is_minimized().unwrap_or(true) {
            return self.expand(w, hold_ms);
        }
        if let Some(serial) = self.reveal.start(Instant::now(), hold_ms) {
            self.collapse.cancel();
            if w.emit("quota-dock-reveal", serial).is_err() {
                return self.expand(w, hold_ms);
            }
        }
        Ok(())
    }
    fn expand(&mut self, w: &WebviewWindow, hold_ms: u64) -> Result<()> {
        let Some(g) = self.attached else {
            return Ok(());
        };
        if self.folded {
            place(w, g.full, false)?;
        }
        self.reveal.cancel();
        self.folded = false;
        self.collapse.cancel();
        self.hover = Hover::default();
        self.hold_until = Some(Instant::now() + Duration::from_millis(hold_ms));
        self.notify(w);
        Ok(())
    }
    fn detach(&mut self, w: &WebviewWindow) -> Result<()> {
        self.saved = None;
        self.dragging = None;
        if self.attached.is_some() {
            self.expand(w, 0)?;
            self.attached = None;
            self.notify(w);
        }
        Ok(())
    }
    fn configure(&mut self, w: &WebviewWindow) -> Result<()> {
        let Some(side) = self.attached.map(|g| g.side).or(self.saved.take()) else {
            return Ok(());
        };
        if self.attached.is_some()
            && !self.folded
            && !interacting()
            && w.is_visible().unwrap_or(false)
            && !w.is_minimized().unwrap_or(true)
        {
            self.remember_resize(w, bounds(w)?)?;
        }
        let (area, dpi) = screen(w, None)?;
        let full = match self.attached {
            Some(g) => g.full,
            None => bounds(w)?,
        };
        let g = geometry(full, area, side, self.length, dpi);
        if self.attached.is_none() {
            place(w, g.full, false)?;
            self.attached = Some(g);
            self.fold(w, Instant::now());
        } else if self.reveal.deadline().is_some() || self.collapse.deadline().is_some() {
            // A length change must not restore a partially hidden tab.
            self.attached = Some(g);
        } else {
            if self.folded {
                place(w, g.tab, true)?;
            }
            self.attached = Some(g);
            self.notify(w);
        }
        Ok(())
    }

    fn tick(&mut self, w: &WebviewWindow) -> Result<()> {
        if let Some((deadline, hold_ms)) = self.reveal.deadline() {
            if Instant::now() >= deadline {
                self.expand(w, hold_ms)?;
            }
            return Ok(());
        }
        if !w.is_visible().unwrap_or(false) || w.is_minimized().unwrap_or(true) || interacting() {
            self.hover.pause();
            return Ok(());
        }
        let now = Instant::now();
        if let Some(before) = self.dragging {
            let r = bounds(w)?;
            if (before.x, before.y) != (r.x, r.y) {
                let p = pointer(w)?;
                let (area, dpi) = screen(w, Some(p))?;
                if let Some(side) = snap(r, area, p, dpi) {
                    let g = geometry(r, area, side, self.length, dpi);
                    place(w, g.full, false)?;
                    self.dragging = None;
                    self.attached = Some(g);
                    self.fold(w, now);
                    return Ok(());
                }
                self.attached = None;
            }
            self.dragging = None;
            self.notify(w);
            return Ok(());
        }
        if self.attached.is_none() {
            return Ok(());
        }
        if let Some((at, _)) = self.collapse.deadline() {
            if now >= at {
                self.finish_fold(w)?;
            }
            return Ok(());
        }
        let live = bounds(w)?;
        self.remember_resize(w, live)?;
        if !self.folded
            && (self.hold_until.is_some_and(|t| now < t)
                || w.get_webview_window("settings").is_some_and(|settings| {
                    settings.is_visible().unwrap_or(false)
                        && !settings.is_minimized().unwrap_or(true)
                }))
        {
            self.hover.pause();
            return Ok(());
        }
        // Windows can adjust the actual window after DPI or display changes.
        let over = inside(live, pointer(w)?);
        if self.hover.due(self.folded, over, now) {
            if self.folded {
                self.request_expand(w, 0)?;
            } else {
                self.fold(w, now);
            }
        }
        Ok(())
    }
}

// Poll only during an explicit move or while docked. At most one pending UI task.
fn watch(w: WebviewWindow) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(80));
        let (send, recv) = std::sync::mpsc::channel();
        let window = w.clone();
        if w.run_on_main_thread(move || {
            let state = window.state::<DockState>();
            // A settings command may be moving the window from another thread.
            // Never block the native event loop waiting for that operation.
            let Ok(mut d) = state.0.try_lock() else {
                let _ = send.send(true);
                return;
            };
            if d.tick(&window).is_err() {
                // A transient cursor/monitor failure must not cancel docking.
                d.hover.pause();
            }
            d.watching = d.attached.is_some() || d.dragging.is_some();
            let _ = send.send(d.watching);
        })
        .is_err()
            || recv.recv() != Ok(true)
        {
            break;
        }
    });
}

pub(crate) fn expand(w: &WebviewWindow) {
    let _ = w
        .state::<DockState>()
        .0
        .lock()
        .unwrap()
        .request_expand(w, 1500);
}
pub(crate) fn detach(w: &WebviewWindow) -> Result<()> {
    w.state::<DockState>().0.lock().unwrap().detach(w)
}

#[tauri::command]
pub(crate) fn dock_widget(
    window: WebviewWindow,
    action: String,
    enabled: bool,
    length: Option<u64>,
    reveal: Option<u32>,
) -> Result<()> {
    if window.label() != "main" {
        return Err("贴边参数无效");
    }
    let state = window.state::<DockState>();
    let mut d = state.0.lock().unwrap();
    if action == "collapsed" {
        if reveal.and_then(|id| d.collapse.acknowledged(id)).is_some() {
            d.finish_fold(&window)?;
        }
        return Ok(());
    }
    if action == "revealed" {
        if let Some(hold_ms) = reveal.and_then(|id| d.reveal.acknowledged(id)) {
            d.expand(&window, hold_ms)?;
        }
        return Ok(());
    }
    d.length = length
        .filter(|n| (80..=9_007_199_254_740_991).contains(n))
        .ok_or("贴边参数无效")?;
    match action.as_str() {
        "configure" if enabled => d.configure(&window)?,
        "configure" | "detach" => d.detach(&window)?,
        "expand" => d.request_expand(&window, 600)?,
        "drag" if enabled => {
            // A click or cancelled native move may never change the position.
            // Keep the original attachment until the release is observed.
            d.expand(&window, 0)?;
            let before = bounds(&window)?;
            window.start_dragging().map_err(|_| "无法拖动")?;
            d.dragging = Some(before);
        }
        _ => return Err("无效的窗口操作"),
    }
    if !d.watching && (d.attached.is_some() || d.dragging.is_some()) {
        d.watching = true;
        watch(window.clone());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const AREA: Rect = Rect {
        x: -1600,
        y: -120,
        width: 1600,
        height: 1020,
    };
    const FULL: Rect = Rect {
        x: -800,
        y: 300,
        width: 500,
        height: 520,
    };
    #[test]
    fn manual_resize_survives_fold_reveal_and_length_change_on_each_edge() {
        for side in SIDES {
            let old = geometry(FULL, AREA, side, 96, 1.5);
            let live = Rect {
                width: 710,
                height: 570,
                ..old.full
            };
            let new = resized(old, live, AREA, 96, 1.5).unwrap();
            assert_eq!((new.full.width, new.full.height), (710, 570));
            assert_eq!(new.side, side);
            let configured = geometry(new.full, AREA, side, 160, 1.5);
            assert_eq!(configured.full, new.full);
            assert_eq!(configured.logical_length, 160.);
            for rect in [new.full, new.tab] {
                match side {
                    "left" => assert_eq!(rect.x, -1600),
                    "right" => assert_eq!(rect.x + rect.width as i32, 0),
                    "top" => assert_eq!(rect.y, -120),
                    _ => assert_eq!(rect.y + rect.height as i32, 900),
                }
            }
            assert!(resized(new, new.tab, AREA, 96, 1.5).is_none());
            assert!(resized(
                new,
                Rect {
                    width: 44,
                    ..new.full
                },
                AREA,
                96,
                1.5
            )
            .is_none());
            assert!(resized(new, Rect { x: 42, ..new.full }, AREA, 96, 1.5).is_none());
            let smaller = resized(
                new,
                Rect {
                    width: 460,
                    ..new.full
                },
                AREA,
                96,
                1.5,
            )
            .unwrap();
            assert_eq!((smaller.full.width, smaller.full.height), (460, 570));
        }
    }

    #[test]
    fn snap_on_release_uses_dip_and_nearest_edge_at_corners() {
        let corner = Rect {
            x: -1583,
            y: -110,
            ..FULL
        };
        assert_eq!(snap(corner, AREA, (-1599, -80), 1.5), Some("left"));
        assert_eq!(snap(corner, AREA, (-1599, -80), 1.), Some("top"));
        assert_eq!(snap(FULL, AREA, (-700, 440), 1.5), None);
    }
    #[test]
    fn tab_is_clamped_but_preferred_length_and_expanded_dimensions_survive() {
        for side in SIDES {
            let g = geometry(FULL, AREA, side, 1200, 1.5);
            assert_eq!((g.full.width, g.full.height), (500, 520));
            let t = g.tab;
            assert!(inside(AREA, (t.x, t.y)));
            assert!(inside(
                AREA,
                (t.x + t.width as i32 - 1, t.y + t.height as i32 - 1)
            ));
            match side {
                "right" => assert_eq!(
                    t,
                    Rect {
                        x: -66,
                        y: -120,
                        width: 66,
                        height: 1020
                    }
                ),
                "left" => assert_eq!(t.x, -1600),
                "top" => assert_eq!(t.y, -120),
                _ => assert_eq!(
                    t,
                    Rect {
                        x: -1600,
                        y: 840,
                        width: 1600,
                        height: 60
                    }
                ),
            }
        }
        let g = geometry(FULL, AREA, "bottom", 96, 1.25);
        assert_eq!(g.tab.width, 120);
        assert_eq!(g.logical_length, 96.);
    }
}
