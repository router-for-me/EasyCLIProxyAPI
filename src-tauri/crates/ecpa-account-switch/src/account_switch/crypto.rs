use aes_gcm::{aead::{Aead, KeyInit, Payload}, Aes256Gcm, Nonce};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use serde::Serialize;
use serde_json::{Map, Value};
use std::fs;
use std::path::Path;

pub(crate) const ENVELOPE_PREFIX: &str = "ECPA_ENC_V1:";
const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 12;

pub(crate) fn fill_random_bytes(target: &mut [u8]) -> Result<(), String> {
    getrandom::fill(target).map_err(|e| format!("Failed to generate random bytes: {e}"))
}

pub(crate) fn write_atomic_secure(path: &Path, content: &[u8]) -> Result<(), String> {
    write_atomic_secure_with_sync(path, content, true)
}

pub(crate) fn write_atomic_secure_with_sync(path: &Path, content: &[u8], sync: bool) -> Result<(), String> {
    let parent = path.parent().ok_or_else(|| format!("Invalid target file path: {}", path.display()))?;
    fs::create_dir_all(parent).map_err(|e| format!("Failed to create directory {}: {e}", parent.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }
    let file_name = path.file_name().and_then(|v| v.to_str()).unwrap_or("data");
    let mut suffix = [0u8; 6];
    let _ = fill_random_bytes(&mut suffix);
    let hex: String = suffix.iter().map(|b| format!("{b:02x}")).collect();
    let temp_path = parent.join(format!(".{file_name}.tmp-{}-{hex}", std::process::id()));
    {
        use std::io::Write;
        let mut options = fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp_path)
            .map_err(|e| format!("Failed to open temporary file {}: {e}", temp_path.display()))?;
        if let Err(e) = file.write_all(content).and_then(|_| if sync { file.sync_all() } else { Ok(()) }) {
            let _ = fs::remove_file(&temp_path);
            return Err(format!("Failed to write temporary file {}: {e}", temp_path.display()));
        }
    }
    #[cfg(windows)]
    if path.exists() {
        if let Err(err) = fs::rename(&temp_path, path) {
            let backup = parent.join(format!(".{file_name}.bak-{hex}"));
            let _ = fs::rename(path, &backup);
            match fs::rename(&temp_path, path) {
                Ok(()) => { let _ = fs::remove_file(&backup); }
                Err(err2) => {
                    let _ = fs::rename(&backup, path);
                    let _ = fs::remove_file(&temp_path);
                    return Err(format!("Failed to replace {}: {err}; retry error: {err2}", path.display()));
                }
            }
        }
        return Ok(());
    }
    fs::rename(&temp_path, path).map_err(|e| {
        let _ = fs::remove_file(&temp_path);
        format!("Failed to commit file {}: {e}", path.display())
    })
}

pub(crate) fn sync_dir_best_effort(dir: &Path) {
    #[cfg(unix)]
    if let Ok(file) = fs::File::open(dir) { let _ = file.sync_all(); }
    #[cfg(not(unix))]
    let _ = dir;
}

pub(crate) fn read_json_map(path: &Path) -> Map<String, Value> {
    if !path.is_file() { return Map::new(); }
    fs::read_to_string(path).ok()
        .and_then(|r| serde_json::from_str::<Value>(&r).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

pub(crate) fn read_json_file(path: &Path, label: &str) -> Result<Option<Value>, String> {
    if !path.is_file() { return Ok(None); }
    let raw = fs::read_to_string(path).map_err(|e| format!("Failed to read {label}: {e}"))?;
    serde_json::from_str::<Value>(&raw).map(Some).map_err(|e| format!("Invalid {label} JSON: {e}"))
}

pub(crate) fn write_json_pretty_secure<T: Serialize>(path: &Path, value: &T, label: &str) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| format!("Failed to serialize {label}: {e}"))?;
    write_atomic_secure(path, &bytes)
}

pub(crate) fn load_or_create_vault_key(key_path: &Path) -> Result<[u8; KEY_LEN], String> {
    if key_path.is_file() {
        let raw = fs::read_to_string(key_path)
            .map_err(|e| format!("Failed to read vault key {}: {e}", key_path.display()))?;
        let decoded = BASE64.decode(raw.trim()).map_err(|e| format!("Failed to decode vault key: {e}"))?;
        return decoded.try_into()
            .map_err(|v: Vec<u8>| format!("Invalid vault key length: expected {KEY_LEN}, got {}", v.len()));
    }
    let mut key = [0u8; KEY_LEN];
    fill_random_bytes(&mut key)?;
    write_atomic_secure(key_path, BASE64.encode(key).as_bytes())?;
    Ok(key)
}

pub(crate) fn aes256_gcm_encrypt(key: &[u8; KEY_LEN], plaintext: &[u8], aad: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|e| format!("AES-256-GCM init failed: {e}"))?;
    let mut nonce_bytes = [0u8; NONCE_LEN];
    fill_random_bytes(&mut nonce_bytes)?;
    let nonce = Nonce::from_slice(&nonce_bytes);
    let ct = match aad {
        Some(aad) => cipher.encrypt(nonce, Payload { msg: plaintext, aad }),
        None => cipher.encrypt(nonce, plaintext),
    }
    .map_err(|e| format!("AES-256-GCM encryption failed: {e}"))?;
    let mut blob = Vec::with_capacity(NONCE_LEN + ct.len());
    blob.extend_from_slice(&nonce_bytes);
    blob.extend_from_slice(&ct);
    Ok(blob)
}

pub(crate) fn aes256_gcm_decrypt(key: &[u8; KEY_LEN], blob: &[u8], aad: Option<&[u8]>) -> Result<Vec<u8>, String> {
    if blob.len() < NONCE_LEN + 16 { return Err("Corrupted encrypted payload: truncated ciphertext".into()); }
    let (nonce_bytes, ct) = blob.split_at(NONCE_LEN);
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|e| format!("AES-256-GCM init failed: {e}"))?;
    let nonce = Nonce::from_slice(nonce_bytes);
    match aad {
        Some(aad) => cipher.decrypt(nonce, Payload { msg: ct, aad }),
        None => cipher.decrypt(nonce, ct),
    }
    .map_err(|_| "AES-256-GCM authentication failed (wrong key or tampered data)".to_string())
}

pub(crate) fn encrypt_envelope(key: &[u8; KEY_LEN], plaintext: &[u8], aad: Option<&[u8]>) -> Result<String, String> {
    Ok(format!("{ENVELOPE_PREFIX}{}", BASE64.encode(aes256_gcm_encrypt(key, plaintext, aad)?)))
}

pub(crate) fn decrypt_envelope(key: &[u8; KEY_LEN], stored: &str, aad: Option<&[u8]>) -> Result<(Vec<u8>, bool), String> {
    let Some(encoded) = stored.trim().strip_prefix(ENVELOPE_PREFIX) else {
        return Ok((stored.as_bytes().to_vec(), false));
    };
    let blob = BASE64.decode(encoded.trim()).map_err(|e| format!("Corrupted account envelope base64: {e}"))?;
    Ok((aes256_gcm_decrypt(key, &blob, aad)?, true))
}

/// Shared Chromium/Electron `os_crypt` helpers used by VS Code Copilot and Devin/Windsurf.
pub(crate) mod os_crypt {
    use super::*;

    pub(crate) const V10_PREFIX: &[u8] = b"v10";
    #[cfg(target_os = "linux")]
    pub(crate) const V11_PREFIX: &[u8] = b"v11";
    #[cfg(not(target_os = "windows"))]
    const CBC_IV: [u8; 16] = [b' '; 16];

    #[cfg(target_os = "windows")]
    fn windows_local_state_key(data_root: &Path) -> Result<[u8; 32], String> {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Cryptography::{CryptUnprotectData, CRYPT_INTEGER_BLOB};

        let content = fs::read_to_string(data_root.join("Local State"))
            .map_err(|e| format!("Failed to read Electron Local State: {e}"))?;
        let json: Value = serde_json::from_str(&content).map_err(|e| format!("Invalid Local State JSON: {e}"))?;
        let b64 = json.get("os_crypt").and_then(|v| v.get("encrypted_key")).and_then(Value::as_str)
            .ok_or("Local State is missing os_crypt.encrypted_key")?;
        let raw = BASE64.decode(b64).map_err(|e| format!("Invalid base64 in encrypted_key: {e}"))?;
        let data = raw.strip_prefix(b"DPAPI").ok_or("Unexpected os_crypt.encrypted_key prefix (expected DPAPI)")?;
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        let ok = unsafe {
            CryptUnprotectData(&input, std::ptr::null_mut(), std::ptr::null(), std::ptr::null_mut(), std::ptr::null(), 0, &mut output)
        };
        if ok == 0 { return Err("Windows DPAPI CryptUnprotectData failed".into()); }
        let decrypted = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec();
        unsafe { LocalFree(output.pbData as _) };
        decrypted.try_into().map_err(|v: Vec<u8>| format!("Unexpected DPAPI AES key length: {}", v.len()))
    }

    #[cfg(not(target_os = "windows"))]
    fn pbkdf2_sha1_16(password: &str, iterations: u32) -> [u8; 16] {
        let mut key = [0u8; 16];
        pbkdf2::pbkdf2_hmac::<sha1::Sha1>(password.as_bytes(), b"saltysalt", iterations, &mut key);
        key
    }

    #[cfg(not(target_os = "windows"))]
    fn encrypt_cbc_prefixed(prefix: &[u8], key: &[u8; 16], plaintext: &[u8]) -> Result<Vec<u8>, String> {
        use aes::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyIvInit};
        let cipher = cbc::Encryptor::<aes::Aes128>::new_from_slices(key, &CBC_IV)
            .map_err(|e| format!("AES-128-CBC init failed: {e}"))?;
        let mut buf = vec![0u8; plaintext.len() + 16 - (plaintext.len() % 16)];
        buf[..plaintext.len()].copy_from_slice(plaintext);
        let ct = cipher.encrypt_padded_mut::<Pkcs7>(&mut buf, plaintext.len())
            .map_err(|e| format!("AES-128-CBC encrypt failed: {e}"))?;
        let mut out = Vec::with_capacity(prefix.len() + ct.len());
        out.extend_from_slice(prefix);
        out.extend_from_slice(ct);
        Ok(out)
    }

    #[cfg(not(target_os = "windows"))]
    fn decrypt_cbc_prefixed(expected_prefix: &[u8], key: &[u8; 16], payload: &[u8]) -> Result<Vec<u8>, String> {
        use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
        let rest = payload.strip_prefix(expected_prefix).ok_or_else(|| {
            format!(
                "Unexpected os_crypt payload prefix (expected {})",
                String::from_utf8_lossy(expected_prefix)
            )
        })?;
        if rest.len() < 16 || rest.len() % 16 != 0 {
            return Err("Truncated or unaligned AES-128-CBC payload".into());
        }
        let cipher = cbc::Decryptor::<aes::Aes128>::new_from_slices(key, &CBC_IV)
            .map_err(|e| format!("AES-128-CBC init failed: {e}"))?;
        let mut buf = rest.to_vec();
        cipher.decrypt_padded_mut::<Pkcs7>(&mut buf)
            .map(|p| p.to_vec())
            .map_err(|e| format!("AES-128-CBC decrypt failed: {e}"))
    }

    #[cfg(target_os = "macos")]
    fn macos_safe_storage_key(candidates: &[(&str, Option<&str>)]) -> Result<[u8; 16], String> {
        for (service, account) in candidates {
            let mut cmd = std::process::Command::new("security");
            cmd.args(["find-generic-password", "-w", "-s", service]);
            if let Some(account) = account { cmd.args(["-a", account]); }
            if let Some(out) = cmd.output().ok().filter(|o| o.status.success()) {
                let value = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !value.is_empty() { return Ok(pbkdf2_sha1_16(&value, 1003)); }
            }
        }
        Err("Failed to read macOS Safe Storage password from Keychain".into())
    }

    #[cfg(target_os = "linux")]
    fn linux_v11_key(app_names: &[&str]) -> Option<[u8; 16]> {
        app_names.iter().find_map(|app| {
            let out = std::process::Command::new("secret-tool").args(["lookup", "application", app]).output().ok()?;
            if !out.status.success() { return None; }
            let val = String::from_utf8_lossy(&out.stdout).trim().to_string();
            (!val.is_empty()).then(|| pbkdf2_sha1_16(&val, 1))
        })
    }

    #[cfg(target_os = "linux")]
    fn linux_v10_key() -> [u8; 16] { pbkdf2_sha1_16("peanuts", 1) }

    pub(crate) fn encrypt_electron_secret(
        data_root: &Path, plaintext: &[u8],
        #[allow(unused_variables)] macos_candidates: &[(&str, Option<&str>)],
        #[allow(unused_variables)] linux_apps: &[&str],
        #[allow(unused_variables)] preferred_prefix: Option<&str>,
    ) -> Result<Vec<u8>, String> {
        #[cfg(target_os = "windows")]
        {
            let blob = aes256_gcm_encrypt(&windows_local_state_key(data_root)?, plaintext, None)?;
            let mut out = Vec::with_capacity(V10_PREFIX.len() + blob.len());
            out.extend_from_slice(V10_PREFIX);
            out.extend_from_slice(&blob);
            Ok(out)
        }
        #[cfg(target_os = "macos")]
        {
            let _ = data_root;
            encrypt_cbc_prefixed(V10_PREFIX, &macos_safe_storage_key(macos_candidates)?, plaintext)
        }
        #[cfg(target_os = "linux")]
        {
            let _ = data_root;
            match preferred_prefix {
                Some("v10") => encrypt_cbc_prefixed(V10_PREFIX, &linux_v10_key(), plaintext),
                Some("v11") => encrypt_cbc_prefixed(V11_PREFIX, &linux_v11_key(linux_apps).ok_or("Linux Secret Service key unavailable")?, plaintext),
                _ => match linux_v11_key(linux_apps) {
                    Some(k) => encrypt_cbc_prefixed(V11_PREFIX, &k, plaintext),
                    None => encrypt_cbc_prefixed(V10_PREFIX, &linux_v10_key(), plaintext),
                },
            }
        }
    }

    pub(crate) fn decrypt_electron_secret(
        data_root: &Path, payload: &[u8],
        #[allow(unused_variables)] macos_candidates: &[(&str, Option<&str>)],
        #[allow(unused_variables)] linux_apps: &[&str],
    ) -> Result<Vec<u8>, String> {
        #[cfg(target_os = "windows")]
        {
            let rest = payload.strip_prefix(V10_PREFIX).ok_or("Invalid Windows v10 encrypted secret buffer")?;
            aes256_gcm_decrypt(&windows_local_state_key(data_root)?, rest, None)
        }
        #[cfg(target_os = "macos")]
        {
            let _ = data_root;
            if !payload.starts_with(V10_PREFIX) {
                return Err("Invalid macOS v10 encrypted secret buffer".into());
            }
            decrypt_cbc_prefixed(V10_PREFIX, &macos_safe_storage_key(macos_candidates)?, payload)
        }
        #[cfg(target_os = "linux")]
        {
            let _ = data_root;
            let (prefix, key) = if payload.starts_with(V11_PREFIX) {
                (V11_PREFIX, linux_v11_key(linux_apps).ok_or("Linux Secret Service key unavailable")?)
            } else if payload.starts_with(V10_PREFIX) {
                (V10_PREFIX, linux_v10_key())
            } else {
                return Err("Invalid Linux v10/v11 encrypted secret buffer".into());
            };
            decrypt_cbc_prefixed(prefix, &key, payload)
        }
    }

    pub(crate) fn decode_buffer_json(raw: &str) -> Option<Vec<u8>> {
        serde_json::from_str::<Value>(raw)
            .ok()?
            .get("data")?
            .as_array()?
            .iter()
            .map(|v| v.as_u64().and_then(|n| u8::try_from(n).ok()))
            .collect()
    }

    pub(crate) fn encode_buffer_json(bytes: &[u8]) -> Result<String, String> {
        serde_json::to_string(&serde_json::json!({ "type": "Buffer", "data": bytes }))
            .map_err(|e| format!("Failed to serialize Electron secret Buffer JSON: {e}"))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn decode_buffer_json_rejects_out_of_range_bytes() {
            assert_eq!(
                decode_buffer_json(r#"{"type":"Buffer","data":[0,118,255]}"#),
                Some(vec![0, 118, 255])
            );
            assert_eq!(decode_buffer_json(r#"{"type":"Buffer","data":[256]}"#), None);
            assert_eq!(decode_buffer_json(r#"{"type":"Buffer","data":[-1]}"#), None);
        }

        #[cfg(not(target_os = "windows"))]
        #[test]
        fn cbc_prefixed_validates_prefix_and_block_alignment() {
            let key = pbkdf2_sha1_16("test-secret", 1);
            let encrypted = encrypt_cbc_prefixed(V10_PREFIX, &key, b"hello").unwrap();
            assert_eq!(
                decrypt_cbc_prefixed(V10_PREFIX, &key, &encrypted).unwrap(),
                b"hello"
            );

            let mut wrong_prefix = encrypted.clone();
            wrong_prefix[..3].copy_from_slice(b"v99");
            assert!(decrypt_cbc_prefixed(V10_PREFIX, &key, &wrong_prefix).is_err());

            let mut unaligned = encrypted.clone();
            unaligned.push(0);
            assert!(decrypt_cbc_prefixed(V10_PREFIX, &key, &unaligned).is_err());
        }

        #[cfg(target_os = "macos")]
        #[test]
        fn macos_decrypt_rejects_non_v10_before_keychain_lookup() {
            let err = decrypt_electron_secret(
                Path::new("."),
                b"bad0123456789abcdef",
                &[],
                &[],
            )
            .unwrap_err();
            assert!(err.contains("v10"), "{err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes256_gcm_round_trips_empty_plaintext_and_rejects_truncated_blob() {
        let key = [0x42u8; KEY_LEN];
        let aad = Some(b"codex:empty".as_slice());

        let blob = aes256_gcm_encrypt(&key, b"", aad).unwrap();
        assert_eq!(blob.len(), NONCE_LEN + 16);
        assert_eq!(aes256_gcm_decrypt(&key, &blob, aad).unwrap(), b"");

        let envelope = encrypt_envelope(&key, b"", aad).unwrap();
        assert_eq!(decrypt_envelope(&key, &envelope, aad).unwrap(), (Vec::new(), true));

        assert!(aes256_gcm_decrypt(&key, &blob[..NONCE_LEN + 15], aad).is_err());
    }
}
