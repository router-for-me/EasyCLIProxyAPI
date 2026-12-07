use aes_gcm::{aead::{Aead, KeyInit}, Aes256Gcm, Nonce};
use base64::{engine::general_purpose::{STANDARD as BASE64, URL_SAFE_NO_PAD as BASE64URL}, Engine as _};
use std::{fs, io::Write, path::Path};

const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 12;

pub(crate) fn fill_random_bytes(target: &mut [u8]) -> Result<(), String> {
    getrandom::fill(target).map_err(|e| format!("Failed to generate random bytes: {e}"))
}

pub(crate) fn generate_credential() -> Result<String, String> {
    let mut raw = [0u8; KEY_LEN];
    fill_random_bytes(&mut raw)?;
    let encoded = BASE64URL.encode(raw);
    raw.fill(0);
    Ok(encoded)
}

fn write_atomic_secure(path: &Path, content: &[u8]) -> Result<(), String> {
    let parent = path.parent().ok_or_else(|| format!("Invalid ranking key path: {}", path.display()))?;
    fs::create_dir_all(parent).map_err(|e| format!("Failed to create directory {}: {e}", parent.display()))?;
    let name = path.file_name().and_then(|v| v.to_str()).unwrap_or("ranking.key");
    let mut suffix = [0u8; 6];
    let _ = fill_random_bytes(&mut suffix);
    let hex: String = suffix.iter().map(|b| format!("{b:02x}")).collect();
    let temp = parent.join(format!(".{name}.tmp-{}-{hex}", std::process::id()));
    {
        let mut opts = fs::OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&temp).map_err(|e| format!("Failed to open temporary key file {}: {e}", temp.display()))?;
        if let Err(e) = file.write_all(content).and_then(|()| file.sync_all()) {
            let _ = fs::remove_file(&temp);
            return Err(format!("Failed to write temporary key file {}: {e}", temp.display()));
        }
    }
    #[cfg(windows)]
    if path.exists() {
        if let Err(err) = fs::rename(&temp, path) {
            let bak = parent.join(format!(".{name}.bak-{hex}"));
            let _ = fs::rename(path, &bak);
            match fs::rename(&temp, path) {
                Ok(()) => { let _ = fs::remove_file(&bak); }
                Err(second) => {
                    let _ = fs::rename(&bak, path);
                    let _ = fs::remove_file(&temp);
                    return Err(format!("Failed to replace {}: {err}; retry error: {second}", path.display()));
                }
            }
        }
        return Ok(());
    }
    fs::rename(&temp, path).map_err(|e| { let _ = fs::remove_file(&temp); format!("Failed to commit key file {}: {e}", path.display()) })
}

pub(crate) fn load_or_create_ranking_key(key_path: &Path) -> Result<[u8; KEY_LEN], String> {
    if key_path.is_file() {
        let raw = fs::read_to_string(key_path).map_err(|e| format!("Failed to read ranking key {}: {e}", key_path.display()))?;
        let decoded = BASE64.decode(raw.trim()).map_err(|e| format!("Failed to decode ranking key: {e}"))?;
        return decoded.as_slice().try_into().map_err(|_| format!("Invalid ranking key length: expected {KEY_LEN}, got {}", decoded.len()));
    }
    let mut key = [0u8; KEY_LEN];
    fill_random_bytes(&mut key)?;
    write_atomic_secure(key_path, BASE64.encode(key).as_bytes())?;
    Ok(key)
}

pub(crate) fn encrypt_ranking_secret(key: &[u8; KEY_LEN], secret: &str) -> Result<(Vec<u8>, Vec<u8>), String> {
    let trimmed = secret.trim();
    if trimmed.is_empty() { return Err("Ranking credential secret is empty".to_string()); }
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|e| format!("Failed to initialize ranking cipher: {e}"))?;
    let mut nonce = [0u8; NONCE_LEN];
    fill_random_bytes(&mut nonce)?;
    let ct = cipher.encrypt(Nonce::from_slice(&nonce), trimmed.as_bytes()).map_err(|e| format!("Failed to encrypt ranking credential: {e}"))?;
    Ok((ct, nonce.to_vec()))
}

pub(crate) fn decrypt_ranking_secret(key: &[u8; KEY_LEN], ciphertext: &[u8], nonce: &[u8]) -> Result<String, String> {
    if ciphertext.is_empty() || nonce.len() != NONCE_LEN {
        return Err("Stored ranking credential is missing or malformed".to_string());
    }
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|e| format!("Failed to initialize ranking cipher: {e}"))?;
    let mut plain = cipher.decrypt(Nonce::from_slice(nonce), ciphertext).map_err(|_| "Failed to decrypt stored ranking credential".to_string())?;
    let secret = std::str::from_utf8(&plain).map(str::to_string).map_err(|_| "Decrypted ranking credential is not valid UTF-8".to_string());
    plain.fill(0);
    secret
}

pub(crate) fn redact_text(input: &str, secrets: &[&str]) -> String {
    let mut out = input.trim().to_string();
    for secret in secrets {
        let s = secret.trim();
        if s.len() >= 8 { out = out.replace(s, "[REDACTED]"); }
    }
    if out.len() > 512 {
        let mut cut = 512;
        while cut > 0 && !out.is_char_boundary(cut) { cut -= 1; }
        out.truncate(cut);
        out.push_str("...");
    }
    out
}
