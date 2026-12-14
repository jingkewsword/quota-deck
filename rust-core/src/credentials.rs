// App-owned, per-user Windows vault entries. Renderer never reads a Key.
pub const GLM_TARGET: &str = "io.github.moyf.quota-deck-rust/glm/https://open.bigmodel.cn";
pub const MAX_KEY: usize = 2048;

pub fn valid(key: &str) -> bool {
    !key.is_empty() && key.len() <= MAX_KEY && key.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

#[cfg(windows)]
mod platform {
    use super::{valid, MAX_KEY};
    use std::{io, ptr::null_mut};
    use windows_sys::Win32::{
        Foundation::ERROR_NOT_FOUND,
        Security::Credentials::{
            CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
            CRED_TYPE_GENERIC,
        },
    };
    use zeroize::{Zeroize, Zeroizing};

    const MAX_BLOB: usize = 2560;

    fn target(name: &str) -> Vec<u16> {
        name.encode_utf16().chain([0]).collect()
    }
    fn missing(e: &io::Error) -> bool {
        e.raw_os_error() == Some(ERROR_NOT_FOUND as i32)
    }
    fn invalid() -> io::Error {
        io::ErrorKind::InvalidData.into()
    }

    fn raw_get(name: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
        let name = target(name);
        let mut p: *mut CREDENTIALW = null_mut();
        if unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut p) } == 0 {
            let e = io::Error::last_os_error();
            return if missing(&e) { Ok(None) } else { Err(e) };
        }
        if p.is_null() {
            return Err(invalid());
        }
        // SAFETY: CredReadW owns the initialized record and blob until CredFree.
        let result = unsafe {
            let row = &*p;
            let n = row.CredentialBlobSize as usize;
            if n == 0 || n > MAX_BLOB || row.CredentialBlob.is_null() {
                Err(invalid())
            } else {
                let bytes = std::slice::from_raw_parts_mut(row.CredentialBlob, n);
                let copy = Zeroizing::new(bytes.to_vec());
                bytes.zeroize();
                Ok(Some(copy))
            }
        };
        unsafe { CredFree(p.cast()) };
        result
    }

    fn raw_set(name: &str, bytes: &[u8]) -> io::Result<()> {
        if bytes.is_empty() || bytes.len() > MAX_BLOB {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut name = target(name);
        let mut user = target("Quota Deck Rust");
        let row = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: name.as_mut_ptr(),
            CredentialBlobSize: bytes.len() as u32,
            CredentialBlob: bytes.as_ptr().cast_mut(),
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

    // The Windows credential store supplies the OS-backed protection, like
    // safeStorage in the original. No separate encrypted file or second layer.
    #[cfg(feature = "providers")]
    pub fn get_blob(name: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
        raw_get(name)
    }
    #[cfg(feature = "providers")]
    pub fn set_blob(name: &str, data: &[u8]) -> io::Result<()> {
        if data.is_empty() || data.len() > MAX_KEY + 64 {
            return Err(invalid());
        }
        raw_set(name, data)
    }
    pub fn get(name: &str) -> io::Result<Option<Zeroizing<String>>> {
        let Some(row) = raw_get(name)? else {
            return Ok(None);
        };
        std::str::from_utf8(&row)
            .ok()
            .filter(|s| valid(s))
            .map(|s| Some(Zeroizing::new(s.to_owned())))
            .ok_or_else(invalid)
    }
    pub fn set(name: &str, key: &str) -> io::Result<()> {
        if !valid(key) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        raw_set(name, key.as_bytes())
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
    fn windows_vault_round_trip_keeps_one_app_owned_entry() {
        let name = format!(
            "io.github.moyf.quota-deck-rust/test/{}",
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
        assert!(get(&name).unwrap().is_none());
        set(&name, "synthetic.example").unwrap();
        assert_eq!(get(&name).unwrap().unwrap().as_str(), "synthetic.example");
        assert!(set(&name, "bad\nkey").is_err());
        let large = vec![b'a'; MAX_KEY + 64];
        raw_set(&name, &large).unwrap();
        assert_eq!(&*raw_get(&name).unwrap().unwrap(), &large);
        clear(&name).unwrap();
        assert!(raw_get(&name).unwrap().is_none());
    }
}

#[cfg(target_os = "macos")]
#[path = "credentials/macos.rs"]
mod platform;

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    use std::io;
    use zeroize::Zeroizing;
    pub fn get(_: &str) -> io::Result<Option<Zeroizing<String>>> {
        Ok(None)
    }
    pub fn set(_: &str, _: &str) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn clear(_: &str) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    #[cfg(feature = "providers")]
    pub fn get_blob(_: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
        Ok(None)
    }
    #[cfg(feature = "providers")]
    pub fn set_blob(_: &str, _: &[u8]) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
pub use platform::{clear, get, set};
#[cfg(target_os = "macos")]
pub(crate) use platform::{raw_get, raw_set};
#[cfg(feature = "providers")]
pub(crate) use platform::{get_blob, set_blob};

#[cfg(test)]
#[test]
fn validates_keys_without_allowing_header_control_characters() {
    assert!(valid("synthetic.example"));
    for invalid in ["", "bad key", "bad\tkey", "bad\nkey", "bad\rkey", "密钥"] {
        assert!(!valid(invalid));
    }
    assert!(!valid(&"a".repeat(MAX_KEY + 1)));
}
