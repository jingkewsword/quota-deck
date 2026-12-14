//! App-owned generic-password items. Never put a secret on a process command
//! line or use a plaintext fallback when Keychain access is denied.
use super::{valid, MAX_KEY};
use security_framework::passwords::{
    delete_generic_password, get_generic_password, set_generic_password,
};
use std::io;
use zeroize::Zeroizing;

const SERVICE: &str = "io.github.moyf.quota-deck-rust";
const ITEM_NOT_FOUND: i32 = -25300; // errSecItemNotFound

fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

pub(crate) fn raw_get(name: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
    match get_generic_password(SERVICE, name) {
        Ok(bytes) => {
            let bytes = Zeroizing::new(bytes);
            if !(1..=MAX_KEY + 64).contains(&bytes.len()) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(Some(bytes))
        }
        Err(e) if e.code() == ITEM_NOT_FOUND => Ok(None),
        Err(_) => Err(denied()),
    }
}

pub(crate) fn raw_set(name: &str, bytes: &[u8]) -> io::Result<()> {
    if !(1..=MAX_KEY + 64).contains(&bytes.len()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    set_generic_password(SERVICE, name, bytes).map_err(|_| denied())
}

#[cfg(feature = "providers")]
pub(crate) use self::{raw_get as get_blob, raw_set as set_blob};

pub fn get(name: &str) -> io::Result<Option<Zeroizing<String>>> {
    let Some(bytes) = raw_get(name)? else {
        return Ok(None);
    };
    let key = std::str::from_utf8(&bytes)
        .ok()
        .filter(|s| valid(s))
        .ok_or(io::ErrorKind::InvalidData)?;
    Ok(Some(Zeroizing::new(key.to_owned())))
}

pub fn set(name: &str, key: &str) -> io::Result<()> {
    if !valid(key) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    raw_set(name, key.as_bytes())
}

pub fn clear(name: &str) -> io::Result<()> {
    match delete_generic_password(SERVICE, name) {
        Ok(()) => Ok(()),
        Err(e) if e.code() == ITEM_NOT_FOUND => Ok(()),
        Err(_) => Err(denied()),
    }
}

#[test]
fn keychain_round_trip_keeps_binary_approvals_and_rejects_invalid_keys() {
    let name = format!("fixture/glm/{}", std::process::id());
    clear(&name).unwrap();
    assert!(get(&name).unwrap().is_none());
    set(&name, "synthetic-only").unwrap();
    assert!(set(&name, "bad\nkey").is_err());
    assert_eq!(get(&name).unwrap().unwrap().as_str(), "synthetic-only");
    let binary = vec![0xa7; MAX_KEY + 64];
    raw_set(&name, &binary).unwrap();
    assert_eq!(*raw_get(&name).unwrap().unwrap(), binary);
    clear(&name).unwrap();
    assert!(raw_get(&name).unwrap().is_none());
}
