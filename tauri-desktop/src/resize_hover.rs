//! Mirror the Windows non-client resize hover into the WebView. The native
//! border sits above the page, so its mouse movement never triggers :hover.

#[tauri::command]
pub(crate) fn watch_resize_hover(window: tauri::WebviewWindow) -> tauri::Result<()> {
    if window.label() != "main" {
        return Ok(());
    }
    #[cfg(windows)]
    {
        let observed = window.clone();
        window.run_on_main_thread(move || windows::subscribe(observed))?;
    }
    Ok(())
}

#[cfg(windows)]
mod windows {
    use std::ptr::null_mut;
    use tauri::{Emitter, WebviewWindow};
    use windows_sys::{
        core::w,
        Win32::{
            Foundation::{HWND, LPARAM, LRESULT, WPARAM},
            UI::{
                Input::KeyboardAndMouse::{
                    TrackMouseEvent, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT,
                },
                Shell::{
                    DefSubclassProc, GetWindowSubclass, RemoveWindowSubclass, SetWindowSubclass,
                },
                WindowsAndMessaging::{
                    FindWindowExW, WM_NCDESTROY, WM_NCMOUSELEAVE, WM_NCMOUSEMOVE,
                },
            },
        },
    };

    const EDGE_SUBCLASS: usize = 1;
    const EVENT: &str = "quota-native-resize-hover";

    struct Observer {
        window: WebviewWindow,
        hovered: bool,
    }

    pub(super) fn subscribe(window: WebviewWindow) {
        let Ok(parent) = window.hwnd() else { return };
        // An undecorated Windows window gets an internal Tauri border HWND.
        // Missing/changed dependency internals leave the CSS hover as fallback.
        unsafe {
            let child = FindWindowExW(
                parent.0 as HWND,
                null_mut(),
                w!("TAURI_DRAG_RESIZE_BORDERS"),
                w!("TAURI_DRAG_RESIZE_WINDOW"),
            );
            let mut previous = 0;
            if child.is_null()
                || GetWindowSubclass(child, Some(on_message), EDGE_SUBCLASS, &mut previous) != 0
            {
                return;
            }
            let observer = Box::into_raw(Box::new(Observer {
                window,
                hovered: false,
            }));
            if SetWindowSubclass(child, Some(on_message), EDGE_SUBCLASS, observer as usize) == 0 {
                drop(Box::from_raw(observer));
            }
        }
    }

    unsafe extern "system" fn on_message(
        child: HWND,
        msg: u32,
        wp: WPARAM,
        lp: LPARAM,
        id: usize,
        data: usize,
    ) -> LRESULT {
        let observer = data as *mut Observer;
        // All callbacks and registration run on the window thread. The
        // subclass owns the box until the native border is destroyed.
        unsafe {
            match msg {
                WM_NCDESTROY => {
                    RemoveWindowSubclass(child, Some(on_message), id);
                    let observer = Box::from_raw(observer);
                    if observer.hovered {
                        let _ = observer.window.emit(EVENT, false);
                    }
                }
                WM_NCMOUSEMOVE if !(*observer).hovered => {
                    let mut request = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE | TME_NONCLIENT,
                        hwndTrack: child,
                        dwHoverTime: 0,
                    };
                    if TrackMouseEvent(&mut request) != 0 {
                        (*observer).hovered = true;
                        let window = (*observer).window.clone();
                        let _ = window.emit(EVENT, true);
                    }
                }
                WM_NCMOUSELEAVE if (*observer).hovered => {
                    (*observer).hovered = false;
                    let window = (*observer).window.clone();
                    let _ = window.emit(EVENT, false);
                }
                _ => {}
            }
            DefSubclassProc(child, msg, wp, lp)
        }
    }
}
