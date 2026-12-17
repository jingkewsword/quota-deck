//! Commands for the widget in this Windows session. Smoke runs stay isolated.
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::{
        GetLastError, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    System::Threading::{
        CreateEventW, OpenEventW, SetEvent, WaitForMultipleObjects, EVENT_MODIFY_STATE,
    },
};

pub const NAME: &str = r"Local\io.github.moyf.quota-deck-tauri";

pub struct Instance {
    show: OwnedHandle,
    quit: OwnedHandle,
}

#[derive(Debug, PartialEq)]
pub enum Command {
    Show,
    Quit,
    Maintain,
}

fn name(prefix: &str, action: &str) -> Vec<u16> {
    format!("{prefix}.{action}")
        .encode_utf16()
        .chain([0])
        .collect()
}

fn create(prefix: &str, action: &str) -> io::Result<(OwnedHandle, bool)> {
    let key = name(prefix, action);
    // SAFETY: key is NUL terminated. A successful call transfers one handle.
    unsafe {
        let raw = CreateEventW(std::ptr::null(), 0, 0, key.as_ptr());
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let exists = GetLastError() == ERROR_ALREADY_EXISTS;
        Ok((OwnedHandle::from_raw_handle(raw), exists))
    }
}

fn open(prefix: &str, action: &str) -> io::Result<Option<OwnedHandle>> {
    let key = name(prefix, action);
    // SAFETY: key remains valid for the call. Only request permission to signal.
    unsafe {
        let raw = OpenEventW(EVENT_MODIFY_STATE, 0, key.as_ptr());
        if !raw.is_null() {
            return Ok(Some(OwnedHandle::from_raw_handle(raw)));
        }
        if GetLastError() == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        Err(io::Error::last_os_error())
    }
}

fn signal(event: OwnedHandle) -> io::Result<()> {
    // SAFETY: the handle stays open until SetEvent returns.
    if unsafe { SetEvent(event.as_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

impl Instance {
    pub fn start(prefix: &str) -> io::Result<Option<Self>> {
        // Preserve the original show event as the single-instance guard.
        let (show, existing) = create(prefix, "show")?;
        if existing {
            signal(show)?;
            return Ok(None);
        }
        let (quit, _) = create(prefix, "quit")?;
        Ok(Some(Self { show, quit }))
    }

    pub fn wait(&self, timeout_ms: u32) -> io::Result<Command> {
        // Give quit priority over simultaneous launches.
        let handles = [self.quit.as_raw_handle(), self.show.as_raw_handle()];
        // SAFETY: both handles belong to self throughout the wait.
        match unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, timeout_ms) } {
            WAIT_OBJECT_0 => Ok(Command::Quit),
            n if n == WAIT_OBJECT_0 + 1 => Ok(Command::Show),
            WAIT_TIMEOUT => Ok(Command::Maintain),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

// A portable restart must wait without waking or closing the old widget.
#[cfg(feature = "portable")]
pub fn wait_until_closed(prefix: &str, timeout: Duration) -> io::Result<()> {
    wait_for_exit(prefix, timeout, false)
}

pub fn request_quit(prefix: &str, timeout: Duration) -> io::Result<()> {
    wait_for_exit(prefix, timeout, true)
}

// Drop the borrowed show handle before sleeping so the last handle can disappear.
fn wait_for_exit(prefix: &str, timeout: Duration, mut send_quit: bool) -> io::Result<()> {
    let start = Instant::now();
    while open(prefix, "show")?.is_some() {
        if send_quit {
            if let Some(event) = open(prefix, "quit")? {
                signal(event)?;
                send_quit = false;
            }
        }
        if start.elapsed() >= timeout {
            return Err(io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_is_idempotent_and_waits_for_the_widget() {
        let id = format!(r"Local\quota-deck-test-{}", std::process::id());
        request_quit(&id, Duration::ZERO).unwrap();
        let app = Instance::start(&id).unwrap().unwrap();
        assert!(Instance::start(&id).unwrap().is_none());
        assert_eq!(app.wait(0).unwrap(), Command::Show);
        let target = id.clone();
        let client = std::thread::spawn(move || request_quit(&target, Duration::from_secs(5)));
        assert_eq!(app.wait(3000).unwrap(), Command::Quit);
        assert!(!client.is_finished());
        drop(app);
        client.join().unwrap().unwrap();
        request_quit(&id, Duration::ZERO).unwrap();
    }

    #[cfg(feature = "portable")]
    #[test]
    fn restart_does_not_signal_or_take_over_an_active_instance() {
        let id = format!(r"Local\quota-deck-restart-test-{}", std::process::id());
        let app = Instance::start(&id).unwrap().unwrap();
        assert_eq!(
            wait_until_closed(&id, Duration::ZERO).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        assert_eq!(app.wait(0).unwrap(), Command::Maintain);
        drop(app);
        wait_until_closed(&id, Duration::ZERO).unwrap();
    }

    #[test]
    fn older_instance_is_not_activated_or_killed() {
        let id = format!(r"Local\quota-deck-old-test-{}", std::process::id());
        let (show, _) = create(&id, "show").unwrap();
        assert_eq!(
            request_quit(&id, Duration::ZERO).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        let (quit, _) = create(&id, "quit").unwrap();
        assert_eq!(Instance { show, quit }.wait(0).unwrap(), Command::Maintain);
    }
}
