// An app-owned, per-Windows-user vault entry. The renderer can set or clear
// credentials, but there is deliberately no IPC command to read them.
pub const GLM_TARGET: &str = "io.github.jingkewsword.quota-deck-rust/glm/https://open.bigmodel.cn";
pub const MAX_KEY: usize = 2048;

pub fn valid(key: &str) -> bool {
    !key.is_empty() && key.len() <= MAX_KEY && key.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

#[cfg(windows)]
mod platform {
    use super::{valid, MAX_KEY};
    use std::{io, ptr};
    use windows_sys::Win32::{
        Foundation::ERROR_NOT_FOUND,
        Security::Credentials::{
            CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
            CRED_TYPE_GENERIC,
        },
    };

    fn target(name: &str) -> Vec<u16> {
        name.encode_utf16().chain([0]).collect()
    }
    fn missing(error: &io::Error) -> bool {
        error.raw_os_error() == Some(ERROR_NOT_FOUND as i32)
    }
    pub fn get(name: &str) -> io::Result<Option<String>> {
        let name = target(name);
        let mut p: *mut CREDENTIALW = ptr::null_mut();
        // CredReadW allocates the buffer, and CredFree must own the cleanup.
        if unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut p) } == 0 {
            let e = io::Error::last_os_error();
            return if missing(&e) { Ok(None) } else { Err(e) };
        }
        if p.is_null() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let result = unsafe {
            let row = &*p;
            let n = row.CredentialBlobSize as usize;
            if n == 0 || n > MAX_KEY || row.CredentialBlob.is_null() {
                Err(io::ErrorKind::InvalidData.into())
            } else {
                let bytes = std::slice::from_raw_parts(row.CredentialBlob, n);
                std::str::from_utf8(bytes)
                    .ok()
                    .filter(|s| valid(s))
                    .map(|s| Some(s.to_owned()))
                    .ok_or_else(|| io::ErrorKind::InvalidData.into())
            }
        };
        unsafe { CredFree(p.cast()) };
        result
    }
    pub fn set(name: &str, key: &str) -> io::Result<()> {
        if !valid(key) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut name = target(name);
        let mut user = target("Quota Deck Rust");
        let row = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: name.as_mut_ptr(),
            CredentialBlobSize: key.len() as u32,
            CredentialBlob: key.as_ptr().cast_mut(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            UserName: user.as_mut_ptr(),
            ..CREDENTIALW::default()
        };
        if unsafe { CredWriteW(&row, 0) } == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
    pub fn clear(name: &str) -> io::Result<()> {
        let name = target(name);
        if unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
            let e = io::Error::last_os_error();
            if !missing(&e) {
                return Err(e);
            }
        }
        Ok(())
    }
    #[cfg(test)]
    #[test]
    fn windows_vault_round_trip_in_an_isolated_test_entry() {
        let name = format!(
            "io.github.jingkewsword.quota-deck-rust/test/{}",
            std::process::id()
        );
        struct Delete(String);
        impl Drop for Delete {
            fn drop(&mut self) {
                let _ = clear(&self.0);
            }
        }
        let _guard = Delete(name.clone());
        clear(&name).unwrap();
        assert_eq!(get(&name).unwrap(), None);
        set(&name, "synthetic.example").unwrap();
        assert_eq!(get(&name).unwrap().as_deref(), Some("synthetic.example"));
        assert!(set(&name, "bad\nkey").is_err());
        assert_eq!(get(&name).unwrap().as_deref(), Some("synthetic.example"));
        set(&name, "replacement.example").unwrap();
        assert_eq!(get(&name).unwrap().as_deref(), Some("replacement.example"));
        clear(&name).unwrap();
        assert_eq!(get(&name).unwrap(), None);
    }
}
#[cfg(not(windows))]
mod platform {
    use std::io;
    pub fn get(_: &str) -> io::Result<Option<String>> {
        Ok(None)
    }
    pub fn set(_: &str, _: &str) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn clear(_: &str) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
pub use platform::{clear, get, set};

#[cfg(test)]
#[test]
fn validates_keys_without_allowing_header_control_characters() {
    assert!(valid("synthetic.example"));
    for invalid in ["", "bad key", "bad\tkey", "bad\nkey", "bad\rkey", "密钥"] {
        assert!(!valid(invalid));
    }
    assert!(!valid(&"a".repeat(MAX_KEY + 1)));
}
