use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Nonce,
};
use base64::{
    engine::general_purpose::{STANDARD as BASE64, URL_SAFE_NO_PAD as BASE64URL},
    Engine as _,
};
use std::{fs, path::Path};

const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 12;
const CREDENTIAL_LEN: usize = 32;

pub(crate) fn fill_random_bytes(target: &mut [u8]) -> Result<(), String> {
    getrandom::fill(target).map_err(|error| format!("Failed to generate random bytes: {error}"))
}

/// Generates a 32-byte cryptographically random writer secret encoded as a
/// 43-character unpadded base64url token per upstream CPA Usage Ranking protocol.
pub(crate) fn generate_credential() -> Result<String, String> {
    let mut raw = [0u8; CREDENTIAL_LEN];
    fill_random_bytes(&mut raw)?;
    let encoded = BASE64URL.encode(raw);
    raw.fill(0);
    Ok(encoded)
}

fn write_atomic_secure(path: &Path, content: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("Invalid ranking key path: {}", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("Failed to create directory {}: {error}", parent.display()))?;

    let file_name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("ranking.key");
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
        let mut file = options.open(&temp_path).map_err(|error| {
            format!(
                "Failed to open temporary key file {}: {error}",
                temp_path.display()
            )
        })?;
        file.write_all(content).map_err(|error| {
            let _ = fs::remove_file(&temp_path);
            format!(
                "Failed to write temporary key file {}: {error}",
                temp_path.display()
            )
        })?;
        file.sync_all().map_err(|error| {
            let _ = fs::remove_file(&temp_path);
            format!(
                "Failed to flush temporary key file {}: {error}",
                temp_path.display()
            )
        })?;
    }

    #[cfg(windows)]
    {
        if path.exists() {
            if let Err(error) = fs::rename(&temp_path, path) {
                let backup = parent.join(format!(".{file_name}.bak-{hex}"));
                let _ = fs::rename(path, &backup);
                match fs::rename(&temp_path, path) {
                    Ok(()) => {
                        let _ = fs::remove_file(&backup);
                    }
                    Err(second_error) => {
                        let _ = fs::rename(&backup, path);
                        let _ = fs::remove_file(&temp_path);
                        return Err(format!(
                            "Failed to replace {}: {error}; retry error: {second_error}",
                            path.display()
                        ));
                    }
                }
            }
            return Ok(());
        }
    }

    fs::rename(&temp_path, path).map_err(|error| {
        let _ = fs::remove_file(&temp_path);
        format!("Failed to commit key file {}: {error}", path.display())
    })
}

pub(crate) fn load_or_create_ranking_key(key_path: &Path) -> Result<[u8; KEY_LEN], String> {
    if key_path.is_file() {
        let raw = fs::read_to_string(key_path)
            .map_err(|error| format!("Failed to read ranking key {}: {error}", key_path.display()))?;
        let decoded = BASE64
            .decode(raw.trim())
            .map_err(|error| format!("Failed to decode ranking key: {error}"))?;
        if decoded.len() != KEY_LEN {
            return Err(format!(
                "Invalid ranking key length: expected {KEY_LEN}, got {}",
                decoded.len()
            ));
        }
        let mut key = [0u8; KEY_LEN];
        key.copy_from_slice(&decoded);
        return Ok(key);
    }

    let mut key = [0u8; KEY_LEN];
    fill_random_bytes(&mut key)?;
    let encoded = BASE64.encode(key);
    write_atomic_secure(key_path, encoded.as_bytes())?;
    Ok(key)
}

pub(crate) fn encrypt_ranking_secret(
    key: &[u8; KEY_LEN],
    secret: &str,
) -> Result<(Vec<u8>, Vec<u8>), String> {
    let trimmed = secret.trim();
    if trimmed.is_empty() {
        return Err("Ranking credential secret is empty".to_string());
    }
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|error| format!("Failed to initialize ranking cipher: {error}"))?;
    let mut nonce_bytes = [0u8; NONCE_LEN];
    fill_random_bytes(&mut nonce_bytes)?;
    let nonce = Nonce::from_slice(&nonce_bytes);
    let ciphertext = cipher
        .encrypt(nonce, trimmed.as_bytes())
        .map_err(|error| format!("Failed to encrypt ranking credential: {error}"))?;
    Ok((ciphertext, nonce_bytes.to_vec()))
}

pub(crate) fn decrypt_ranking_secret(
    key: &[u8; KEY_LEN],
    ciphertext: &[u8],
    nonce: &[u8],
) -> Result<String, String> {
    if ciphertext.is_empty() || nonce.len() != NONCE_LEN {
        return Err("Stored ranking credential is missing or malformed".to_string());
    }
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|error| format!("Failed to initialize ranking cipher: {error}"))?;
    let nonce = Nonce::from_slice(nonce);
    let mut plaintext = cipher
        .decrypt(nonce, ciphertext)
        .map_err(|_| "Failed to decrypt stored ranking credential".to_string())?;
    let secret = String::from_utf8(plaintext.clone())
        .map_err(|_| "Decrypted ranking credential is not valid UTF-8".to_string());
    plaintext.fill(0);
    secret
}

/// Scrubs any secret material and Bearer tokens from error text before logging or returning to UI.
pub(crate) fn redact_text(input: &str, secrets: &[&str]) -> String {
    let mut out = input.trim().to_string();
    for secret in secrets {
        let s = secret.trim();
        if s.len() >= 8 {
            out = out.replace(s, "[REDACTED]");
        }
    }
    if out.len() > 512 {
        let mut cut = 512;
        while cut > 0 && !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
        out.push_str("...");
    }
    out
}
