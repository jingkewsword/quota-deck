//! One live collector per data directory. No PID files, timeouts or stale-lock cleanup.
//! A clone keeps ownership until the last in-flight refresh has also finished.
use quota_deck_core::providers;
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

/// The last request owns both the lock and its read-only display channel.
pub struct Lease {
    pub(crate) relay: crate::follow::Relay,
    profile: PathBuf,
    last_poll: Mutex<u64>,
    _file: File,
}

const POLL_FILE: &str = "quota-last-poll-v1";

/// A timestamp can delay a request only after acquiring the real OS lock.
/// Never use it to break a lease, infer a crash, or identify a user.
fn next_poll(record: &Value, now: u64) -> Option<u64> {
    let at = record["at"].as_u64()?;
    let minutes = record["minutes"].as_u64()?;
    if record["v"] != 1 || at == 0 || at > now || !(1..=60).contains(&minutes) {
        return None;
    }
    at.checked_add(minutes * 60_000).filter(|due| *due > now)
}

impl Lease {
    pub(crate) fn remember_poll(&self, at: u64, minutes: u64) {
        let Ok(mut last) = self.last_poll.lock() else {
            return;
        };
        if at <= *last || at > providers::clock() {
            return;
        }
        let marker = json!({"v":1,"at":at,"minutes":minutes.clamp(1,60)});
        // Do not truncate another file through an existing link. Only this
        // collector writes the marker, even with concurrent provider replies.
        let tmp = self
            .profile
            .join(format!(".quota-poll-{}-{at}", std::process::id()));
        let Ok(mut file) = OpenOptions::new().create_new(true).write(true).open(&tmp) else {
            return;
        };
        let written = file.write_all(marker.to_string().as_bytes());
        drop(file);
        if written
            .and_then(|_| fs::rename(&tmp, self.profile.join(POLL_FILE)))
            .is_ok()
        {
            *last = at;
        } else {
            let _ = fs::remove_file(tmp);
        }
    }

    fn due(&self, now: u64) -> Option<u64> {
        let bytes = providers::read_bounded(&self.profile.join(POLL_FILE), 256).ok()?;
        next_poll(&serde_json::from_slice(&bytes).ok()?, now)
    }
}

#[derive(Default)]
pub struct Collector {
    held: Mutex<Option<Arc<Lease>>>,
    // Keep only the local display frame while waiting out an inherited interval.
    pub(crate) observed: Mutex<Option<(PathBuf, Value)>>,
}

pub enum Turn {
    Collect(Arc<Lease>),
    Follow,
    WaitUntil(u64),
}

impl Collector {
    /// Scheduled refreshes may inherit a predecessor's deadline. An explicit
    /// refresh skips the delay but still has to win the same exclusive lock.
    pub fn turn(&self, profile: &Path, automatic: bool) -> Result<Turn, &'static str> {
        let Some(lease) = self.acquire(profile)? else {
            return Ok(Turn::Follow);
        };
        let mut previous = self.observed.lock().map_err(|_| "无法读取跟随状态")?;
        if automatic && previous.as_ref().is_some_and(|(path, _)| path == profile) {
            if let Some(due) = lease.due(providers::clock()) {
                return Ok(Turn::WaitUntil(due));
            }
        }
        *previous = None;
        Ok(Turn::Collect(lease))
    }

    pub fn acquire(&self, profile: &Path) -> Result<Option<Arc<Lease>>, &'static str> {
        const ERROR: &str = "无法锁定采集目录，已暂停查询";
        let mut guard = self.held.lock().map_err(|_| ERROR)?;
        if let Some(file) = guard.as_ref() {
            return if file.profile == profile {
                Ok(Some(file.clone()))
            } else {
                Err(ERROR)
            };
        }
        fs::create_dir_all(profile).map_err(|_| ERROR)?;
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        // Node's FileHandle uses shared access. Denying sharing here also excludes
        // the Windows Electron build, whichever application starts first.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(0);
        }
        let file = match options.open(profile.join("quota-collector.lock")) {
            Ok(file) => file,
            #[cfg(windows)]
            Err(error) if error.raw_os_error() == Some(32) => return Ok(None),
            Err(_) => return Err(ERROR),
        };
        #[cfg(not(windows))]
        match file.try_lock() {
            Ok(()) => (),
            Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
            Err(_) => return Err(ERROR),
        }
        let file = Arc::new(Lease {
            relay: crate::follow::Relay::default(),
            profile: profile.to_owned(),
            last_poll: Mutex::default(),
            _file: file,
        });
        *guard = Some(file.clone());
        Ok(Some(file))
    }

    pub fn active(&self) -> Option<Arc<Lease>> {
        self.held.lock().ok()?.clone()
    }

    pub fn disconnect(&self) {
        if let Ok(mut frame) = self.observed.lock() {
            *frame = None;
        }
        if let Ok(mut guard) = self.held.lock() {
            *guard = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_scheduled_handover_inherits_a_valid_deadline() {
        let now = providers::clock();
        let root = std::env::temp_dir().join(format!("qd-poll-{}-{now}", std::process::id()));
        let first = Collector::default();
        let next = Collector::default();
        let owner = first.acquire(&root).unwrap().unwrap();
        owner.remember_poll(now - 20_000, 5);
        owner.remember_poll(now - 30_000, 1);
        assert!(matches!(next.turn(&root, false), Ok(Turn::Follow)));
        *next.observed.lock().unwrap() = Some((root.clone(), Value::Null));
        drop(owner);
        first.disconnect();
        assert!(matches!(next.turn(&root,true),Ok(Turn::WaitUntil(at)) if at == now+280_000));
        assert!(matches!(first.turn(&root, true), Ok(Turn::Follow)));
        assert!(matches!(next.turn(&root, false), Ok(Turn::Collect(_))));
        next.disconnect();
        assert!(matches!(first.turn(&root, true), Ok(Turn::Collect(_))));
        first.disconnect();
        for marker in [
            Value::Null,
            json!({"v":1,"at":now+1,"minutes":5}),
            json!({"v":1,"at":now-60_000,"minutes":1}),
            json!({"v":1,"at":now,"minutes":61}),
            json!({"v":2,"at":now,"minutes":1}),
        ] {
            assert_eq!(next_poll(&marker, now), None);
        }
        fs::remove_file(root.join(POLL_FILE)).unwrap();
        fs::remove_file(root.join("quota-collector.lock")).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn duplicate_observes_until_last_request_finishes() {
        let root = std::env::temp_dir().join(format!(
            "qd-collector-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let a = Collector::default();
        let b = Collector::default();
        let request = a.acquire(&root).unwrap().unwrap();
        assert!(a.acquire(&root).unwrap().is_some());
        assert!(b.acquire(&root).unwrap().is_none());
        a.disconnect();
        assert!(b.acquire(&root).unwrap().is_none());
        drop(request);
        assert!(b.acquire(&root).unwrap().is_some());
        b.disconnect();
        fs::remove_file(root.join("quota-collector.lock")).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
