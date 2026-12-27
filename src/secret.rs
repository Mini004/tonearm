//! The login, encrypted by Windows for this user account (DPAPI). Other accounts and other PCs
//! cannot read the file.

use serde::{Deserialize, Serialize};
use std::path::Path;
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};

const LOGIN: &str = "login.bin";

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Login {
    pub client_id: String,
    pub refresh_token: String,
}

fn crypt(data: &[u8], protect: bool) -> Option<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    let null = std::ptr::null();
    // SAFETY: `input` points at `data` for the call, `out` is freed below as the API asks.
    unsafe {
        let ok = if protect {
            CryptProtectData(&input, null, null.cast(), null.cast(), null.cast(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        } else {
            CryptUnprotectData(&input, std::ptr::null_mut(), null.cast(), null.cast(), null.cast(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        };
        if ok == 0 || out.pbData.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData.cast());
        Some(bytes)
    }
}

/// The content of an encrypted file.
pub fn kept(dir: &Path, name: &str) -> Option<Vec<u8>> {
    crypt(&std::fs::read(dir.join(name)).ok()?, false)
}

pub fn keep(dir: &Path, name: &str, plain: &[u8]) -> Result<(), String> {
    let bytes = crypt(plain, true).ok_or("Windows could not encrypt it")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let part = dir.join(format!("{name}.part"));
    std::fs::write(&part, bytes).and_then(|()| std::fs::rename(part, dir.join(name))).map_err(|e| e.to_string())
}

#[cfg(test)]
fn file(dir: &Path) -> std::path::PathBuf {
    dir.join(LOGIN)
}

pub fn load(dir: &Path) -> Login {
    kept(dir, LOGIN).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save(dir: &Path, login: &Login) -> Result<(), String> {
    keep(dir, LOGIN, &serde_json::to_vec(login).map_err(|e| e.to_string())?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_login_is_encrypted_and_reads_back() {
        let dir = std::env::temp_dir().join(format!("tonearm-login-{}", std::process::id()));
        assert_eq!(load(&dir).refresh_token, "");
        save(&dir, &Login { client_id: "abc".into(), refresh_token: "made-up-token".into() }).unwrap();
        let raw = std::fs::read(file(&dir)).unwrap();
        assert!(!raw.windows(7).any(|w| w == b"made-up"));
        assert_eq!(load(&dir).refresh_token, "made-up-token");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
