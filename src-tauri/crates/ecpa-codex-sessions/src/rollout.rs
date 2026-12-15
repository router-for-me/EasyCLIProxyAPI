use crate::{is_locked_io_error, BUF_READ_CAP};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub(crate) const ZSTD_MAGIC: [u8; 4] = [0x28, 0xb5, 0x2f, 0xfd];
const ZSTD_WINDOW_LOG_MAX: u32 = 27;
const MAX_DECOMPRESSED_ROLLOUT_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RolloutFileIdentity {
    pub(crate) len: u64,
    pub(crate) modified: Option<SystemTime>,
}

impl RolloutFileIdentity {
    pub(crate) fn from_metadata(meta: &fs::Metadata) -> Self {
        Self {
            len: meta.len(),
            modified: meta.modified().ok(),
        }
    }

    pub(crate) fn capture(path: &Path) -> io::Result<Self> {
        fs::metadata(path).map(|m| Self::from_metadata(&m))
    }

    pub(crate) fn matches_path(self, path: &Path) -> io::Result<bool> {
        Ok(Self::capture(path)? == self)
    }
}

pub(crate) fn is_zstd_rollout_path(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| {
            let lower = name.to_ascii_lowercase();
            lower.ends_with(".jsonl.zst")
        })
}

pub(crate) fn is_rollout_file_path(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| {
            let lower = name.to_ascii_lowercase();
            lower.ends_with(".jsonl") || lower.ends_with(".jsonl.zst")
        })
}

pub(crate) fn strip_rollout_extension(file_name: &str) -> Option<&str> {
    let lower = file_name.to_ascii_lowercase();
    if lower.ends_with(".jsonl.zst") {
        file_name.get(..file_name.len().checked_sub(10)?)
    } else if lower.ends_with(".jsonl") {
        file_name.get(..file_name.len().checked_sub(6)?)
    } else {
        None
    }
}

/// Returns the uncompressed `.jsonl` path stored in Codex SQLite `threads.rollout_path`
/// even when the durable file on disk is stored as `.jsonl.zst`.
pub(crate) fn logical_rollout_db_path(path: &Path) -> PathBuf {
    if is_zstd_rollout_path(path) {
        let raw = path.to_string_lossy();
        if let Some(stripped) = raw.strip_suffix(".zst").or_else(|| raw.strip_suffix(".ZST")) {
            return PathBuf::from(stripped);
        }
    }
    path.to_path_buf()
}

/// Resolves a stored rollout path against `codex_home`, falling back from `.jsonl`
/// to its `.jsonl.zst` compressed companion when only the compressed file exists.
pub(crate) fn resolve_rollout_candidate(codex_home: &Path, path: &Path) -> PathBuf {
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else {
        codex_home.join(path)
    };
    if candidate.is_file() {
        return candidate;
    }
    if candidate
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"))
    {
        let compressed = PathBuf::from(format!("{}.zst", candidate.to_string_lossy()));
        if compressed.is_file() {
            return compressed;
        }
    }
    candidate
}

fn is_ascii_uuid(candidate: &str) -> bool {
    candidate.len() == 36
        && candidate.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// Extracts `(logical_thread_id, physical_rollout_id)` from a rollout filename.
/// For reverted/forked files (`rollout-...-<logical>_<physical>.jsonl[.zst]`),
/// returns both IDs; for standard files (`rollout-...-<id>.jsonl[.zst]`), returns `(id, id)`.
pub(crate) fn rollout_file_ids_from_file_name(path: &Path) -> Option<(String, String)> {
    let file_name = path.file_name()?.to_str()?;
    let stem = strip_rollout_extension(file_name)?.strip_prefix("rollout-")?;
    if let Some(pair_start) = stem.len().checked_sub(73) {
        if let Some(pair) = stem.get(pair_start..) {
            let bytes = pair.as_bytes();
            if bytes[36] == b'_' {
                let logical = &pair[..36];
                let physical = &pair[37..];
                if is_ascii_uuid(logical) && is_ascii_uuid(physical) {
                    return Some((logical.to_string(), physical.to_string()));
                }
            }
        }
    }
    let single = stem.get(stem.len().checked_sub(36)?..)?;
    is_ascii_uuid(single).then(|| (single.to_string(), single.to_string()))
}

pub(crate) fn open_rollout_reader(path: &Path) -> io::Result<(Box<dyn Read>, bool)> {
    let mut input = BufReader::with_capacity(BUF_READ_CAP, File::open(path)?);
    let magic = input.fill_buf()?;
    let compressed = magic.starts_with(&ZSTD_MAGIC) || is_zstd_rollout_path(path);
    if compressed {
        let mut decoder = zstd::stream::read::Decoder::with_buffer(input)?;
        decoder.window_log_max(ZSTD_WINDOW_LOG_MAX)?;
        Ok((Box::new(decoder), true))
    } else {
        Ok((Box::new(input), false))
    }
}

pub(crate) fn stream_rollout_lines(
    path: &Path,
    err_ctx: &str,
    on_line: impl FnMut(&[u8]) -> Result<(), String>,
) -> Result<(bool, u64), String> {
    let (reader, compressed) = open_rollout_reader(path).map_err(|e| format!("{err_ctx}: {e}"))?;
    Ok((compressed, stream_reader_lines(reader, err_ctx, on_line)?))
}

pub(crate) fn stream_reader_lines(
    reader: impl Read,
    err_ctx: &str,
    mut on_line: impl FnMut(&[u8]) -> Result<(), String>,
) -> Result<u64, String> {
    let mut buffered = BufReader::with_capacity(BUF_READ_CAP, reader);
    let mut buf = Vec::with_capacity(4096);
    let mut total_bytes = 0u64;
    loop {
        buf.clear();
        let read = buffered
            .read_until(b'\n', &mut buf)
            .map_err(|e| format!("{err_ctx}: {e}"))?;
        if read == 0 {
            break;
        }
        total_bytes = total_bytes.saturating_add(read as u64);
        if total_bytes > MAX_DECOMPRESSED_ROLLOUT_BYTES {
            return Err(format!(
                "{err_ctx}: rollout decompressed size exceeds safety limit"
            ));
        }
        on_line(&buf)?;
    }
    Ok(total_bytes)
}

pub(crate) fn decode_rollout_bytes(
    raw: &[u8],
    is_zstd_hint: bool,
    err_ctx: &str,
) -> Result<(Vec<u8>, bool), String> {
    let compressed = raw.starts_with(&ZSTD_MAGIC) || is_zstd_hint;
    if !compressed {
        return Ok((raw.to_vec(), false));
    }
    let mut decoder = zstd::stream::read::Decoder::new(raw)
        .map_err(|e| format!("{err_ctx}: failed to initialize zstd decoder: {e}"))?;
    decoder
        .window_log_max(ZSTD_WINDOW_LOG_MAX)
        .map_err(|e| format!("{err_ctx}: failed to configure zstd decoder: {e}"))?;
    let mut out = Vec::new();
    let mut limited = (&mut decoder).take(MAX_DECOMPRESSED_ROLLOUT_BYTES + 1);
    limited
        .read_to_end(&mut out)
        .map_err(|e| format!("{err_ctx}: failed to decompress zstd rollout: {e}"))?;
    if out.len() as u64 > MAX_DECOMPRESSED_ROLLOUT_BYTES {
        return Err(format!(
            "{err_ctx}: rollout decompressed size exceeds safety limit"
        ));
    }
    Ok((out, true))
}

pub(crate) fn encode_rollout_bytes(
    plain: &[u8],
    compress: bool,
    err_ctx: &str,
) -> Result<Vec<u8>, String> {
    if !compress {
        return Ok(plain.to_vec());
    }
    zstd::stream::encode_all(plain, 3)
        .map_err(|e| format!("{err_ctx}: failed to compress zstd rollout: {e}"))
}

/// Acquires non-blocking advisory locks on any existing Codex writer-lock files for
/// the given thread IDs. Returns `Ok(None)` when another process currently holds a lock.
pub(crate) fn acquire_batch_coordination(codex_home: &Path) -> Result<Vec<File>, String> {
    let path = codex_home.join("thread-writer-locks/.coordination.lock");
    if !path.is_file() { return Ok(Vec::new()); }
    try_lock_files(vec![path])?.ok_or_else(|| {
        "Codex writer coordination is busy. Quit Codex and retry.".to_string()
    })
}

pub(crate) fn try_acquire_existing_writer_locks(
    codex_home: &Path,
    thread_ids: &[&str],
) -> Result<Option<Vec<File>>, String> {
    let lock_dir = codex_home.join("thread-writer-locks");
    if !lock_dir.is_dir() {
        return Ok(Some(Vec::new()));
    }
    let mut candidates = Vec::with_capacity(thread_ids.len());
    for id in thread_ids {
        let trimmed = id.trim();
        if trimmed.is_empty()
            || trimmed.contains('/')
            || trimmed.contains('\\')
            || trimmed.contains("..")
        {
            continue;
        }
        let path = lock_dir.join(format!("{trimmed}.lock"));
        if path.is_file() && !candidates.contains(&path) {
            candidates.push(path);
        }
    }
    try_lock_files(candidates)
}

fn try_lock_files(candidates: Vec<PathBuf>) -> Result<Option<Vec<File>>, String> {
    let mut held = Vec::with_capacity(candidates.len());
    for lock_path in candidates {
        let file = match OpenOptions::new().read(true).write(true).open(&lock_path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) if is_locked_io_error(&e) => return Ok(None),
            Err(e) => {
                return Err(format!(
                    "Failed to open writer lock {}: {e}",
                    lock_path.display()
                ))
            }
        };
        match file.try_lock() {
            Ok(()) => held.push(file),
            Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
            Err(std::fs::TryLockError::Error(e)) if is_locked_io_error(&e) => return Ok(None),
            Err(std::fs::TryLockError::Error(e)) => {
                return Err(format!(
                    "Failed to lock writer lock {}: {e}",
                    lock_path.display()
                ))
            }
        }
    }
    Ok(Some(held))
}
