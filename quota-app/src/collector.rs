//! One live collector per data directory. No PID files, timeouts or stale-lock cleanup.
//! A clone keeps ownership until the last in-flight refresh has also finished.
use std::{
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

/// The last request owns both the lock and its read-only display channel.
pub struct Lease {
    pub(crate) relay: crate::follow::Relay,
    _file: File,
}

#[derive(Default)]
pub struct Collector(Mutex<Option<(PathBuf, Arc<Lease>)>>);

impl Collector {
    pub fn acquire(&self, profile: &Path) -> Result<Option<Arc<Lease>>, &'static str> {
        const ERROR: &str = "无法锁定采集目录，已暂停查询";
        let mut guard = self.0.lock().map_err(|_| ERROR)?;
        if let Some((path, file)) = guard.as_ref() {
            return if path == profile {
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
            _file: file,
        });
        *guard = Some((profile.to_owned(), file.clone()));
        Ok(Some(file))
    }

    pub fn active(&self) -> Option<Arc<Lease>> {
        self.0.lock().ok()?.as_ref().map(|(_, file)| file.clone())
    }

    pub fn disconnect(&self) {
        if let Ok(mut guard) = self.0.lock() {
            *guard = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
