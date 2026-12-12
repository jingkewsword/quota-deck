// Only Quota Deck history-scope.enc, never provider credentials or other profiles.
// Electron 45.3.2 uses Chromium's DPAPIKeyProvider (v10: AES-256-GCM).
use super::format;
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::{
    aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM},
    rand::{SecureRandom, SystemRandom},
};
use serde_json::{json, Value};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::fs::OpenOptionsExt,
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    },
};
use zeroize::{Zeroize, Zeroizing};

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| io::Error::other("random source unavailable"))?;
    Ok(bytes)
}

fn dpapi(input: &[u8], encrypt: bool) -> io::Result<Zeroizing<Vec<u8>>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        pbData: input.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    // SAFETY: input/output are live for the call. On success Windows owns the
    // returned allocation until we wipe it and release it with LocalFree.
    unsafe {
        let ok = if encrypt {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        if output.pbData.is_null() {
            return Err(invalid());
        }
        let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let copy = Zeroizing::new(bytes.to_vec());
        bytes.zeroize();
        LocalFree(output.pbData.cast());
        Ok(copy)
    }
}

fn read_bounded(path: &Path, max: usize) -> io::Result<Vec<u8>> {
    let file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(invalid());
    }
    let mut data = Vec::new();
    file.take(max as u64 + 1).read_to_end(&mut data)?;
    if data.len() > max {
        return Err(invalid());
    }
    Ok(data)
}

fn install_new(path: &Path, contents: &[u8]) -> io::Result<()> {
    let temp = path.with_extension(format!("qd-{}.tmp", format::hex(&random::<12>()?)));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let result = (|| {
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        // Same-directory atomic publication: never replace an existing file.
        fs::hard_link(&temp, path)
    })();
    let _ = fs::remove_file(temp);
    match result {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        result => result,
    }
}

fn os_key(profile: &Path, may_initialize: bool) -> io::Result<Zeroizing<Vec<u8>>> {
    let path = profile.join("Local State");
    const MAX: usize = 4 * 1024 * 1024;
    let bytes = match read_bounded(&path, MAX) {
        Err(e) if e.kind() == io::ErrorKind::NotFound && may_initialize => {
            let key = Zeroizing::new(random::<32>()?);
            let mut encoded = b"DPAPI".to_vec();
            encoded.extend_from_slice(&dpapi(key.as_ref(), true)?);
            install_new(
                &path,
                &serde_json::to_vec(&json!({
                    "os_crypt":{"encrypted_key":STANDARD.encode(encoded)}
                }))?,
            )?;
            read_bounded(&path, MAX)?
        }
        result => result?,
    };
    let value: Value = serde_json::from_slice(&bytes)?;
    let encrypted = value["os_crypt"]["encrypted_key"]
        .as_str()
        .ok_or_else(invalid)?;
    if encrypted.len() > 8192 {
        return Err(invalid());
    }
    let wrapped = STANDARD.decode(encrypted).map_err(|_| invalid())?;
    let key = dpapi(wrapped.strip_prefix(b"DPAPI").ok_or_else(invalid)?, false)?;
    if key.len() != 32 {
        return Err(invalid());
    }
    Ok(key)
}

fn aead(key: &[u8]) -> io::Result<LessSafeKey> {
    Ok(LessSafeKey::new(
        UnboundKey::new(&AES_256_GCM, key).map_err(|_| invalid())?,
    ))
}

fn history_key(profile: &Path) -> io::Result<Zeroizing<[u8; 32]>> {
    history_key_with_mode(profile, true)
}

fn history_key_with_mode(profile: &Path, writable: bool) -> io::Result<Zeroizing<[u8; 32]>> {
    let encrypted = profile.join("history-scope.enc");
    let history = profile.join("quota-history.jsonl");
    let may_initialize = writable && match fs::metadata(&history) {
        Ok(meta) => meta.is_file() && meta.len() == 0,
        Err(e) if e.kind() == io::ErrorKind::NotFound => true,
        Err(e) => return Err(e),
    };
    let blob = match read_bounded(&encrypted, 4096) {
        Err(e) if e.kind() == io::ErrorKind::NotFound && may_initialize => {
            let key = os_key(profile, true)?;
            let nonce = random::<12>()?;
            let seed = Zeroizing::new(random::<32>()?);
            let mut sealed = Zeroizing::new(format::hex(seed.as_ref()).into_bytes());
            aead(&key)?
                .seal_in_place_append_tag(
                    Nonce::assume_unique_for_key(nonce),
                    Aad::empty(),
                    &mut *sealed,
                )
                .map_err(|_| invalid())?;
            let mut blob = b"v10".to_vec();
            blob.extend_from_slice(&nonce);
            blob.extend_from_slice(&sealed);
            install_new(&encrypted, &blob)?;
            read_bounded(&encrypted, 4096)?
        }
        result => result?,
    };
    if blob.len() != 3 + 12 + 64 + 16 || !blob.starts_with(b"v10") {
        return Err(invalid());
    }
    let key = os_key(profile, false)?;
    let nonce = Nonce::try_assume_unique_for_key(&blob[3..15]).map_err(|_| invalid())?;
    let mut bytes = Zeroizing::new(blob[15..].to_vec());
    let hex = aead(&key)?
        .open_in_place(nonce, Aad::empty(), &mut bytes)
        .map_err(|_| invalid())?;
    let mut out = Zeroizing::new([0_u8; 32]);
    for (i, pair) in hex.chunks_exact(2).enumerate() {
        let nibble = |x| match x {
            b'0'..=b'9' => Ok(x - b'0'),
            b'a'..=b'f' => Ok(10 + x - b'a'),
            _ => Err(invalid()),
        };
        out[i] = nibble(pair[0])? * 16 + nibble(pair[1])?;
    }
    Ok(out)
}

pub fn read_only(
    profile: &Path,
    workspace: &str,
    member: &str,
    now: u64,
) -> io::Result<Vec<Value>> {
    let scope = format::scope(&*history_key_with_mode(profile, false)?, workspace, member);
    let mut file = File::open(profile.join("quota-history.jsonl"))?;
    format::read_only(&mut file, &scope, now)
}

pub fn record(
    profile: &Path,
    workspace: &str,
    member: &str,
    data: &Value,
    now: u64,
    interval: u64,
    same_account: impl FnOnce() -> bool,
) -> io::Result<Vec<Value>> {
    fs::create_dir_all(profile)?;
    let scope = format::scope(&*history_key(profile)?, workspace, member);
    // FILE_SHARE_READ only. Exclude other opens for append/write/replacement
    // for the scan + append, including another copy of either runtime.
    let mut file = OpenOptions::new()
        .read(true)
        .append(true)
        .create(true)
        .share_mode(1)
        .open(profile.join("quota-history.jsonl"))?;
    format::append(&mut file, &scope, data, now, interval, same_account)
}

pub fn record_glm(
    profile: &Path,
    provider: &Value,
    interval: u64,
    still_current: impl Fn() -> bool,
) -> io::Result<()> {
    let Some(record) = format::glm_record(provider, interval) else {
        return Ok(());
    };
    if !still_current() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    fs::create_dir_all(profile)?;
    // Same append exclusion as the Codex path. A fresh GLM-only session must
    // not make the original scope-key bootstrap reject this profile later.
    let mut file = OpenOptions::new()
        .read(true)
        .append(true)
        .create(true)
        .share_mode(1)
        .open(profile.join("quota-history.jsonl"))?;
    if file.metadata()?.len() == 0 {
        history_key(profile)?;
    }
    format::append_glm(&mut file, &record, still_current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glm_only_startup_still_allows_later_codex_history() {
        let profile = std::env::temp_dir().join(format!(
            "qd-history-glm-first-{}",
            format::hex(&random::<8>().unwrap())
        ));
        let now = 1_800_000_000_000_u64;
        record_glm(
            &profile,
            &json!({"dataAt":now,"error":null,"data":{
                "level":"pro","tokenWindow":{"usedPercent":40,"resetAt":now+60_000},
                "others":[]
            }}),
            60_000,
            || true,
        )
        .unwrap();
        let original = fs::read_to_string(profile.join("quota-history.jsonl")).unwrap();
        let first: Value = serde_json::from_str(original.trim_end()).unwrap();
        assert_eq!(first["provider"], "glm");
        assert!(first.get("historyScope").is_none());
        let r = record(
            &profile,
            "test-workspace",
            "test-member",
            &json!({"windows":[{
                "id":"primary_window","usedPercent":20,"periodMs":18_000_000,"resetAt":now+60_000
            }]}),
            now,
            60_000,
            || true,
        )
        .unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0]["provider"], "codex");
        assert!(fs::read_to_string(profile.join("quota-history.jsonl"))
            .unwrap()
            .starts_with(&original));
        fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn no_new_key_when_existing_nonempty_history_lost_its_key() {
        let profile = std::env::temp_dir().join(format!(
            "qd-history-lost-{}",
            format::hex(&random::<8>().unwrap())
        ));
        fs::create_dir(&profile).unwrap();
        fs::write(profile.join("quota-history.jsonl"), b"old rows").unwrap();
        assert!(history_key(&profile).is_err());
        assert!(!profile.join("history-scope.enc").exists());
        assert!(!profile.join("Local State").exists());
        fs::remove_dir_all(&profile).unwrap();
    }

    #[test]
    fn protected_scope_stays_stable_and_fails_closed_on_damage() {
        let profile = std::env::temp_dir().join(format!(
            "qd-history-crypto-{}",
            format::hex(&random::<8>().unwrap())
        ));
        fs::create_dir(&profile).unwrap();
        assert!(read_only(&profile, "workspace", "member", 1).is_err());
        assert_eq!(fs::read_dir(&profile).unwrap().count(), 0);
        let key = history_key(&profile).unwrap();
        let path = profile.join("history-scope.enc");
        let state = fs::read(profile.join("Local State")).unwrap();
        let original = fs::read(&path).unwrap();
        assert_eq!(&*history_key(&profile).unwrap(), &*key);
        assert_eq!(fs::read(&path).unwrap(), original);
        let mut broken = original;
        *broken.last_mut().unwrap() ^= 1;
        fs::write(&path, &broken).unwrap();
        assert!(history_key(&profile).is_err());
        assert_eq!(fs::read(&path).unwrap(), broken);
        assert_eq!(fs::read(profile.join("Local State")).unwrap(), state);
        fs::remove_dir_all(&profile).unwrap();
    }

    #[test]
    #[ignore = "requires isolated Electron fixtures generated in Windows CI"]
    fn real_electron_round_trip() {
        let root = std::path::PathBuf::from(std::env::var_os("QD_HISTORY_TEST_ROOT").unwrap());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let data = json!({"planType":"plus","credits":1,
            "windows":[{"id":"primary_window","label":"5h 窗口","usedPercent":25,
                "resetAt":now+60_000,"periodMs":18_000_000}]});
        let original = root.join("electron-first");
        let prefix = fs::read(original.join("quota-history.jsonl")).unwrap();
        let key = fs::read(original.join("history-scope.enc")).unwrap();
        let state = fs::read(original.join("Local State")).unwrap();
        let rows = record(
            &original,
            "test-workspace",
            "test-member",
            &data,
            now,
            60_000,
            || true,
        )
        .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["data"]["windows"][0]["usedPercent"], 10.0);
        assert_eq!(rows[1]["data"]["windows"][0]["usedPercent"], 25.0);
        assert!(fs::read(original.join("quota-history.jsonl"))
            .unwrap()
            .starts_with(&prefix));
        assert_eq!(fs::read(original.join("Local State")).unwrap(), state);
        assert_eq!(fs::read(original.join("history-scope.enc")).unwrap(), key);
        let fresh = record(
            &root.join("rust-first"),
            "test-workspace",
            "test-member",
            &data,
            now,
            60_000,
            || true,
        )
        .unwrap();
        assert_eq!(fresh.len(), 1);
    }
}
