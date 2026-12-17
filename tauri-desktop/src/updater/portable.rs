//! Windows portable updates. Only the running, signed-update-aware client
//! chooses the destination. No external updater, shell or installer is needed.
use super::Outcome;
use std::{
    env, fs,
    io::{self, Read, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
use tempfile::{Builder, TempPath};

static PREVIOUS: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
const BACKUP: &str = "QUOTA_DECK_PORTABLE_RESTART";
const PREFIX: &str = ".quota-deck-";
const SUFFIX: &str = ".previous.exe";
const WRITE_ERROR: &str = "无法替换免安装版，请检查程序目录写入权限或手动更新";
const RESTORE_ERROR: &str = "恢复失败，请从程序目录中的 .quota-deck-*.previous.exe 启动旧版";
const START_ERROR: &str = "新版无法启动，仍使用当前版本";

fn stage(exe: &Path, bytes: &[u8]) -> io::Result<TempPath> {
    let mut file = Builder::new()
        .prefix(PREFIX)
        .suffix(".exe")
        .tempfile_in(exe.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    Ok(file.into_temp_path())
}

// Recheck the actual on-disk image against the authenticated download. Keep
// this handle across CreateProcess so it cannot be swapped under the launcher.
fn lock_image(path: &Path, verified: &[u8]) -> io::Result<fs::File> {
    let mut file = fs::OpenOptions::new().read(true).share_mode(1).open(path)?; // FILE_SHARE_READ
    if file.metadata()?.len() != verified.len() as u64 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut buffer = [0u8; 16384];
    for chunk in verified.chunks(buffer.len()) {
        file.read_exact(&mut buffer[..chunk.len()])?;
        if &buffer[..chunk.len()] != chunk {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    Ok(file)
}

// Use the same synthetic WebView readiness check as the release jobs. The old
// widget remains running and the real profile is never opened by this probe.
fn probe(exe: &Path, version: &str) -> io::Result<()> {
    let sandbox = tempfile::tempdir()?;
    let root = sandbox.path();
    let ready = root.join("ready");
    let mut child = Command::new(exe)
        .arg("--smoke-test")
        .env_remove(BACKUP)
        .env_remove("GLM_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .env_remove("CODEX_ACCESS_TOKEN")
        .env("QUOTA_DECK_PORTABLE_PROBE", "1")
        .env("QUOTA_DECK_HOME_DIR", root)
        .env("QUOTA_DECK_USER_DATA_DIR", root)
        .env("CODEX_HOME", root.join("codex"))
        .env("WEBVIEW2_USER_DATA_FOLDER", root.join("webview"))
        .env("QUOTA_DECK_SMOKE_READY_FILE", &ready)
        .spawn()?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if status.success()
                && fs::read_to_string(&ready)? == format!("QUOTA_DECK_PORTABLE_READY {version}")
            {
                return Ok(());
            }
            return Err(io::ErrorKind::InvalidData.into());
        }
        if start.elapsed() > Duration::from_secs(45) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

// A running Windows image can be renamed but not overwritten. Keep the
// backup in the same directory, outside any automatic temp-file cleanup.
fn swap(
    exe: &Path,
    staged: TempPath,
    bytes: &[u8],
    launch: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> Outcome<()> {
    let backup = Builder::new()
        .prefix(PREFIX)
        .rand_bytes(16)
        .suffix(SUFFIX)
        .tempfile_in(exe.parent().ok_or(WRITE_ERROR)?)
        .map_err(|_| WRITE_ERROR)?
        .into_temp_path()
        .keep()
        .map_err(|_| WRITE_ERROR)?;
    if fs::rename(exe, &backup).is_err() {
        let _ = fs::remove_file(backup);
        return Err(WRITE_ERROR);
    }
    if staged.persist_noclobber(exe).is_err() {
        if exe.exists() || fs::rename(&backup, exe).is_err() {
            return Err(RESTORE_ERROR);
        }
        return Err(WRITE_ERROR);
    }
    let result = lock_image(exe, bytes).and_then(|_lock| launch(exe, &backup));
    if result.is_err() {
        fs::rename(&backup, exe).map_err(|_| RESTORE_ERROR)?;
        return Err(START_ERROR);
    }
    Ok(())
}

pub(super) fn install(bytes: &[u8], version: &str) -> Outcome<()> {
    let exe = env::current_exe().map_err(|_| WRITE_ERROR)?;
    let staged = stage(&exe, bytes).map_err(|_| WRITE_ERROR)?;
    {
        let _lock = lock_image(&staged, bytes).map_err(|_| WRITE_ERROR)?;
        probe(&staged, version).map_err(|_| START_ERROR)?;
    }
    swap(&exe, staged, bytes, |target, backup| {
        Command::new(target)
            .env(BACKUP, backup.file_name().unwrap())
            .spawn()
            .map(|_| ())
    })
}

fn backup_path(exe: &Path, name: &str) -> Option<PathBuf> {
    let token = name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    if token.len() != 16 || !token.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    let path = exe.with_file_name(name);
    (path != exe).then_some(path)
}

// Wait before the normal single-instance check, or the new process would
// just signal the old widget and disappear. Never accept a deletion path.
pub(crate) fn finish_restart() {
    let Ok(name) = env::var(BACKUP) else { return };
    env::remove_var(BACKUP);
    let Some(backup) = env::current_exe().ok().and_then(|p| backup_path(&p, &name)) else {
        return;
    };
    if crate::instance::wait_until_closed(crate::instance::NAME, Duration::from_secs(30)).is_ok() {
        let _ = PREVIOUS.set(backup);
    }
}

pub(crate) fn renderer_started() {
    if let Some(backup) = PREVIOUS.get() {
        let _ = fs::remove_file(backup);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swap_preserves_name_and_restores_old_image_on_launch_failure() {
        let root = tempfile::tempdir().unwrap();
        let exe = root.path().join("额度 Widget 1.exe");
        fs::write(&exe, b"old").unwrap();
        let staged = stage(&exe, b"new").unwrap();
        let result = swap(&exe, staged, b"new", |target, backup| {
            assert_eq!(target, exe);
            assert_eq!(fs::read(target)?, b"new");
            assert_eq!(fs::read(backup)?, b"old");
            Err(io::ErrorKind::PermissionDenied.into())
        });
        assert_eq!(result, Err(START_ERROR));
        assert_eq!(fs::read(&exe).unwrap(), b"old");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn modified_image_is_not_started_and_unrelated_files_are_untouched() {
        let root = tempfile::tempdir().unwrap();
        let exe = root.path().join("app.exe");
        fs::write(&exe, b"old").unwrap();
        assert_eq!(
            swap(&exe, stage(&exe, b"bad").unwrap(), b"new", |_, _| panic!(
                "unverified launch"
            )),
            Err(START_ERROR)
        );
        assert_eq!(fs::read(&exe).unwrap(), b"old");
        assert!(backup_path(&exe, "../app.exe").is_none());
        assert!(backup_path(&exe, ".quota-deck-12345678901234/5.previous.exe").is_none());
    }

    #[test]
    fn live_windows_image_can_swap_and_be_relaunched() {
        // Run this test in a private copy so the actual test executable and
        // the user's running widget are never renamed.
        const CHILD: &str = "QD_TEST_SWAP_CHILD";
        if env::var_os(CHILD).is_some() {
            let exe = env::current_exe().unwrap();
            let bytes = fs::read(&exe).unwrap();
            swap(
                &exe,
                stage(&exe, &bytes).unwrap(),
                &bytes,
                |target, backup| {
                    assert_eq!(
                        backup_path(target, backup.file_name().unwrap().to_str().unwrap())
                            .as_deref(),
                        Some(backup)
                    );
                    let status = Command::new(target)
                        .env_remove(CHILD)
                        .arg("--list")
                        .stdout(std::process::Stdio::null())
                        .status()?;
                    assert!(status.success());
                    Ok(())
                },
            )
            .unwrap();
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("Quota Deck 测试.exe");
        fs::copy(env::current_exe().unwrap(), &exe).unwrap();
        let status = Command::new(&exe)
            .env(CHILD, "yes")
            .args([
                "--exact",
                "updater::portable::tests::live_windows_image_can_swap_and_be_relaunched",
            ])
            .status()
            .unwrap();
        assert!(status.success());
        assert!(exe.exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}
