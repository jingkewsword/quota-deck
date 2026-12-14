//! A profile override must be dedicated to Tauri. Never adopt the standard
//! Electron directory, even when it only has GLM rows and no scope sidecar.
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
};

// Resolve aliases of the existing part before creating any subdirectories.
fn resolved(path: &Path) -> io::Result<PathBuf> {
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(_) => {
                return Ok(ancestor
                    .canonicalize()?
                    .join(path.strip_prefix(ancestor).unwrap()))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::NotFound.into())
}

pub fn dedicated(path: &Path, data: &Path) -> io::Result<PathBuf> {
    let path = resolved(path)?;
    let data = resolved(data)?;
    let legacy = "quota-deck-community";
    let under_legacy = path
        .strip_prefix(&data)
        .ok()
        .and_then(|p| p.iter().next())
        .is_some_and(|part| part.eq_ignore_ascii_case(legacy));
    if under_legacy || path.starts_with(resolved(&data.join(legacy))?) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(path)
}

pub struct Instance {
    _lock: File,
}

pub fn acquire(profile: &Path) -> io::Result<Option<Instance>> {
    fs::create_dir_all(profile)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(profile.join("quota-widget.lock"))?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    match file.try_lock() {
        Ok(()) => Ok(Some(Instance { _lock: file })),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    #[test]
    fn duplicate_launch_and_old_profile_aliases_fail_closed() {
        let data = std::env::temp_dir().join(format!("qd-lock-{}", std::process::id()));
        let legacy = data.join("quota-deck-community");
        let alias = data.join("alias");
        fs::create_dir(&data).unwrap();
        fs::create_dir(&legacy).unwrap();
        symlink(&legacy, &alias).unwrap();
        for path in [
            &legacy,
            &alias,
            &alias.join("not-created"),
            &data.join("QUOTA-DECK-COMMUNITY"),
        ] {
            assert!(dedicated(path, &data).is_err());
        }
        assert_eq!(fs::read_dir(&legacy).unwrap().count(), 0);
        let dir = dedicated(&data.join("new"), &data).unwrap();
        let guard = acquire(&dir).unwrap().unwrap();
        assert!(acquire(&dir).unwrap().is_none());
        drop(guard);
        assert!(acquire(&dir).unwrap().is_some());
        let lock = dir.join("quota-widget.lock");
        assert_eq!(fs::metadata(&lock).unwrap().permissions().mode() & 0o077, 0);
        fs::remove_file(&lock).unwrap();
        symlink(&alias, &lock).unwrap();
        assert!(acquire(&dir).is_err());
        fs::remove_file(lock).unwrap();
        fs::remove_file(alias).unwrap();
        fs::remove_dir(legacy).unwrap();
        fs::remove_dir(dir).unwrap();
        fs::remove_dir(data).unwrap();
    }
}
