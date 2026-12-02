//! Pure-Rust Electron ASAR archive reader, extractor, and packer.
//!
//! Avoids requiring Node.js or `@electron/asar` CLI at runtime while producing
//! standard Chromium-Pickle-framed `.asar` archives compatible with Electron.

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

const PICKLE_SIZE_PREFIX: u32 = 4;

fn read_u32_le(reader: &mut impl Read) -> Result<u32, String> {
    let mut buf = [0u8; 4];
    reader
        .read_exact(&mut buf)
        .map_err(|e| format!("Failed to read ASAR header integer: {e}"))?;
    Ok(u32::from_le_bytes(buf))
}

fn validate_entry_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
    {
        return Err(format!("Unsafe ASAR entry name: {name:?}"));
    }
    Ok(())
}

fn read_asar_header_bytes(asar_path: &Path) -> Result<(Vec<u8>, u64), String> {
    let mut file =
        File::open(asar_path).map_err(|e| format!("Failed to open ASAR '{}': {e}", asar_path.display()))?;
    let size_pickle_len = read_u32_le(&mut file)?;
    if size_pickle_len != PICKLE_SIZE_PREFIX {
        return Err(format!(
            "Unsupported ASAR size pickle header length: {size_pickle_len}"
        ));
    }
    let header_size = read_u32_le(&mut file)?;
    let header_pickle_payload = read_u32_le(&mut file)?;
    if header_pickle_payload < 4 || header_size < header_pickle_payload {
        return Err("Corrupt ASAR header pickle dimensions".to_string());
    }
    let json_len = read_u32_le(&mut file)? as usize;
    if json_len > 128 * 1024 * 1024 || json_len as u32 > header_pickle_payload - 4 {
        return Err("ASAR header JSON length is out of bounds".to_string());
    }
    let mut json_bytes = vec![0u8; json_len];
    file.read_exact(&mut json_bytes)
        .map_err(|e| format!("Failed to read ASAR header JSON: {e}"))?;
    let data_offset = 8u64 + u64::from(header_size);
    Ok((json_bytes, data_offset))
}

/// Reads the JSON header and byte offset of the payload data section from an ASAR file.
pub(crate) fn read_asar_header(asar_path: &Path) -> Result<(Value, u64), String> {
    let (json_bytes, data_offset) = read_asar_header_bytes(asar_path)?;
    let header: Value = serde_json::from_slice(&json_bytes)
        .map_err(|e| format!("Failed to parse ASAR header JSON: {e}"))?;
    Ok((header, data_offset))
}

/// Returns the SHA-256 of the raw header JSON, which is the value Electron records for an
/// archive under `ElectronAsarIntegrity` in the bundle `Info.plist`.
pub(crate) fn header_sha256(asar_path: &Path) -> Result<String, String> {
    let (json_bytes, _) = read_asar_header_bytes(asar_path)?;
    Ok(format!("{:x}", Sha256::digest(&json_bytes)))
}

/// Reads a single file entry from an ASAR archive by POSIX relative path (e.g. `"package.json"`).
pub(crate) fn read_asar_file(asar_path: &Path, relative_posix: &str) -> Result<Vec<u8>, String> {
    let (header, data_offset) = read_asar_header(asar_path)?;
    let mut current = &header;
    for segment in relative_posix.split('/').filter(|s| !s.is_empty()) {
        validate_entry_name(segment)?;
        current = current
            .get("files")
            .and_then(Value::as_object)
            .and_then(|files| files.get(segment))
            .ok_or_else(|| format!("Entry '{relative_posix}' not found in ASAR"))?;
    }
    if current.get("unpacked").and_then(Value::as_bool) == Some(true) {
        let unpacked_root = PathBuf::from(format!("{}.unpacked", asar_path.display()));
        let unpacked_path = unpacked_root.join(relative_posix);
        return fs::read(&unpacked_path)
            .map_err(|e| format!("Failed to read unpacked ASAR entry '{relative_posix}': {e}"));
    }
    let size = current
        .get("size")
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("ASAR entry '{relative_posix}' is missing size"))?;
    let offset = current
        .get("offset")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(|| format!("ASAR entry '{relative_posix}' is missing offset"))?;
    let mut file =
        File::open(asar_path).map_err(|e| format!("Failed to open ASAR '{}': {e}", asar_path.display()))?;
    file.seek(SeekFrom::Start(data_offset + offset))
        .map_err(|e| format!("Failed to seek ASAR entry '{relative_posix}': {e}"))?;
    let mut buf = vec![0u8; size as usize];
    file.read_exact(&mut buf)
        .map_err(|e| format!("Failed to read ASAR entry '{relative_posix}': {e}"))?;
    Ok(buf)
}

/// Extracts an ASAR archive (and any companion `<name>.unpacked` entries) into `dest_dir`.
pub(crate) fn extract_asar(asar_path: &Path, dest_dir: &Path) -> Result<(), String> {
    let (header, data_offset) = read_asar_header(asar_path)?;
    fs::create_dir_all(dest_dir)
        .map_err(|e| format!("Failed to create ASAR extract directory '{}': {e}", dest_dir.display()))?;
    let unpacked_root = PathBuf::from(format!("{}.unpacked", asar_path.display()));
    let mut archive =
        File::open(asar_path).map_err(|e| format!("Failed to open ASAR '{}': {e}", asar_path.display()))?;

    fn walk(
        node: &Value,
        rel_dir: &Path,
        dest_root: &Path,
        unpacked_root: &Path,
        archive: &mut File,
        data_offset: u64,
    ) -> Result<(), String> {
        let Some(files) = node.get("files").and_then(Value::as_object) else {
            return Ok(());
        };
        for (name, entry) in files {
            validate_entry_name(name)?;
            let rel_path = rel_dir.join(name);
            let out_path = dest_root.join(&rel_path);
            if entry.get("files").is_some() {
                fs::create_dir_all(&out_path)
                    .map_err(|e| format!("Failed to create directory '{}': {e}", out_path.display()))?;
                walk(entry, &rel_path, dest_root, unpacked_root, archive, data_offset)?;
                continue;
            }
            if let Some(link) = entry.get("link").and_then(Value::as_str) {
                // Skip symlink creation failures gracefully or validate inside root
                if Path::new(link)
                    .components()
                    .any(|c| matches!(c, Component::RootDir | Component::Prefix(_)))
                {
                    return Err(format!("ASAR contains absolute symlink target: {link:?}"));
                }
                if let Some(parent) = out_path.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("Failed to create parent directory: {e}"))?;
                }
                #[cfg(unix)]
                {
                    let _ = std::os::unix::fs::symlink(link, &out_path);
                }
                #[cfg(windows)]
                {
                    // Copy target if resolved within dest later, or record placeholder if missing
                    let target = dest_root.join(link);
                    if target.is_file() {
                        let _ = fs::copy(&target, &out_path);
                    }
                }
                continue;
            }
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed to create parent directory: {e}"))?;
            }
            if entry.get("unpacked").and_then(Value::as_bool) == Some(true) {
                let unpacked_src = unpacked_root.join(&rel_path);
                if unpacked_src.is_file() {
                    fs::copy(&unpacked_src, &out_path).map_err(|e| {
                        format!(
                            "Failed to copy unpacked ASAR file '{}': {e}",
                            unpacked_src.display()
                        )
                    })?;
                }
                continue;
            }
            let size = entry
                .get("size")
                .and_then(Value::as_u64)
                .ok_or_else(|| format!("ASAR file '{}' missing size", rel_path.display()))?;
            let offset = entry
                .get("offset")
                .and_then(Value::as_str)
                .and_then(|s| s.parse::<u64>().ok())
                .ok_or_else(|| format!("ASAR file '{}' missing offset", rel_path.display()))?;
            archive
                .seek(SeekFrom::Start(data_offset + offset))
                .map_err(|e| format!("Failed to seek ASAR file '{}': {e}", rel_path.display()))?;
            let mut out_file = File::create(&out_path)
                .map_err(|e| format!("Failed to create extracted file '{}': {e}", out_path.display()))?;
            let mut limited = archive.take(size);
            let copied = std::io::copy(&mut limited, &mut out_file)
                .map_err(|e| format!("Failed to extract ASAR file '{}': {e}", rel_path.display()))?;
            if copied != size {
                return Err(format!(
                    "Truncated ASAR entry '{}': expected {size} bytes, read {copied}",
                    rel_path.display()
                ));
            }
            #[cfg(unix)]
            if entry.get("executable").and_then(Value::as_bool) == Some(true) {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&out_path, fs::Permissions::from_mode(0o755));
            }
        }
        Ok(())
    }

    walk(&header, Path::new(""), dest_dir, &unpacked_root, &mut archive, data_offset)
}

fn should_unpack(rel_posix: &str, unpack_dir_prefix: Option<&str>) -> bool {
    let Some(prefix) = unpack_dir_prefix else {
        return false;
    };
    let clean = prefix.trim_matches('/');
    if clean.is_empty() {
        return false;
    }
    rel_posix == clean || rel_posix.starts_with(&format!("{clean}/"))
}

/// Packs `src_dir` into an ASAR archive at `dest_asar`.
///
/// If `unpack_dir` is provided (e.g. `Some("node_modules/chrome-devtools-mcp")`),
/// files under that relative directory are marked `"unpacked": true` and copied to
/// `<dest_asar>.unpacked/<rel_path>`, matching `@electron/asar pack --unpack-dir`.
pub(crate) fn pack_asar(
    src_dir: &Path,
    dest_asar: &Path,
    unpack_dir: Option<&str>,
) -> Result<(), String> {
    let unpacked_root = PathBuf::from(format!("{}.unpacked", dest_asar.display()));
    let mut payload_files: Vec<PathBuf> = Vec::new();
    let mut next_offset: u64 = 0;

    fn build_tree(
        dir: &Path,
        rel_posix: &str,
        unpack_dir: Option<&str>,
        unpacked_root: &Path,
        payload_files: &mut Vec<PathBuf>,
        next_offset: &mut u64,
    ) -> Result<Value, String> {
        let mut sorted_entries: BTreeMap<String, PathBuf> = BTreeMap::new();
        let read_dir = fs::read_dir(dir)
            .map_err(|e| format!("Failed to read directory '{}' for ASAR pack: {e}", dir.display()))?;
        for entry in read_dir {
            let entry = entry.map_err(|e| format!("Failed to iterate directory entry: {e}"))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            sorted_entries.insert(name, entry.path());
        }

        let mut files_map = Map::new();
        for (name, path) in sorted_entries {
            let child_rel = if rel_posix.is_empty() {
                name.clone()
            } else {
                format!("{rel_posix}/{name}")
            };
            let meta = fs::symlink_metadata(&path)
                .map_err(|e| format!("Failed to stat '{}': {e}", path.display()))?;
            if meta.is_dir() {
                let mut dir_obj = Map::new();
                let sub = build_tree(
                    &path,
                    &child_rel,
                    unpack_dir,
                    unpacked_root,
                    payload_files,
                    next_offset,
                )?;
                if let Some(sub_files) = sub.get("files") {
                    dir_obj.insert("files".to_string(), sub_files.clone());
                }
                if should_unpack(&child_rel, unpack_dir) {
                    dir_obj.insert("unpacked".to_string(), Value::Bool(true));
                }
                files_map.insert(name, Value::Object(dir_obj));
            } else if meta.is_file() {
                let size = meta.len();
                let mut file_obj = Map::new();
                file_obj.insert("size".to_string(), Value::from(size));
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if meta.permissions().mode() & 0o111 != 0 {
                        file_obj.insert("executable".to_string(), Value::Bool(true));
                    }
                }
                if should_unpack(&child_rel, unpack_dir) {
                    file_obj.insert("unpacked".to_string(), Value::Bool(true));
                    let target = unpacked_root.join(&child_rel);
                    if let Some(parent) = target.parent() {
                        fs::create_dir_all(parent)
                            .map_err(|e| format!("Failed to create unpacked directory: {e}"))?;
                    }
                    fs::copy(&path, &target).map_err(|e| {
                        format!(
                            "Failed to copy unpacked file '{}' to '{}': {e}",
                            path.display(),
                            target.display()
                        )
                    })?;
                } else {
                    file_obj.insert("offset".to_string(), Value::String(next_offset.to_string()));
                    *next_offset += size;
                    payload_files.push(path);
                }
                files_map.insert(name, Value::Object(file_obj));
            }
        }
        let mut root = Map::new();
        root.insert("files".to_string(), Value::Object(files_map));
        Ok(Value::Object(root))
    }

    let header = build_tree(
        src_dir,
        "",
        unpack_dir,
        &unpacked_root,
        &mut payload_files,
        &mut next_offset,
    )?;
    let header_json =
        serde_json::to_vec(&header).map_err(|e| format!("Failed to serialize ASAR header: {e}"))?;
    let json_len = u32::try_from(header_json.len())
        .map_err(|_| "ASAR header JSON exceeds u32 length".to_string())?;
    let padding = (4 - (header_json.len() % 4)) % 4;
    let padded_json_len = json_len + padding as u32;
    let header_pickle_payload = padded_json_len + 4;
    let header_size = header_pickle_payload + 4;

    if let Some(parent) = dest_asar.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create ASAR parent directory: {e}"))?;
    }
    let mut out = File::create(dest_asar)
        .map_err(|e| format!("Failed to create ASAR '{}': {e}", dest_asar.display()))?;
    out.write_all(&PICKLE_SIZE_PREFIX.to_le_bytes())
        .and_then(|_| out.write_all(&header_size.to_le_bytes()))
        .and_then(|_| out.write_all(&header_pickle_payload.to_le_bytes()))
        .and_then(|_| out.write_all(&json_len.to_le_bytes()))
        .and_then(|_| out.write_all(&header_json))
        .and_then(|_| out.write_all(&vec![0u8; padding]))
        .map_err(|e| format!("Failed to write ASAR header: {e}"))?;

    for path in payload_files {
        let mut file = File::open(&path)
            .map_err(|e| format!("Failed to read file '{}' for ASAR pack: {e}", path.display()))?;
        std::io::copy(&mut file, &mut out)
            .map_err(|e| format!("Failed to append '{}' to ASAR: {e}", path.display()))?;
    }
    out.flush()
        .map_err(|e| format!("Failed to flush ASAR '{}': {e}", dest_asar.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asar_pack_read_and_extract_roundtrip_with_unpacked_dir() {
        let root = ecpa_core::unique_test_temp_path("cpa-asar-roundtrip");
        let src = root.join("src");
        let out_asar = root.join("out/app.asar");
        let extracted = root.join("extracted");

        fs::create_dir_all(src.join("dist")).unwrap();
        fs::create_dir_all(src.join("node_modules/chrome-devtools-mcp/bin")).unwrap();
        fs::write(src.join("package.json"), r#"{"name":"antigravity","version":"2.36.0"}"#).unwrap();
        fs::write(src.join("dist/main.js"), "\"use strict\";\nconsole.log('ok');\n").unwrap();
        fs::write(
            src.join("node_modules/chrome-devtools-mcp/bin/cli.js"),
            "#!/usr/bin/env node\n",
        )
        .unwrap();

        pack_asar(&src, &out_asar, Some("node_modules/chrome-devtools-mcp")).unwrap();
        assert!(out_asar.is_file());
        assert!(root
            .join("out/app.asar.unpacked/node_modules/chrome-devtools-mcp/bin/cli.js")
            .is_file());

        let pkg = read_asar_file(&out_asar, "package.json").unwrap();
        assert_eq!(
            String::from_utf8(pkg).unwrap(),
            r#"{"name":"antigravity","version":"2.36.0"}"#
        );

        let unpacked_cli =
            read_asar_file(&out_asar, "node_modules/chrome-devtools-mcp/bin/cli.js").unwrap();
        assert_eq!(String::from_utf8(unpacked_cli).unwrap(), "#!/usr/bin/env node\n");

        extract_asar(&out_asar, &extracted).unwrap();
        assert_eq!(
            fs::read_to_string(extracted.join("dist/main.js")).unwrap(),
            "\"use strict\";\nconsole.log('ok');\n"
        );
        assert_eq!(
            fs::read_to_string(extracted.join("node_modules/chrome-devtools-mcp/bin/cli.js"))
                .unwrap(),
            "#!/usr/bin/env node\n"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn asar_header_sha256_hashes_only_the_header_json() {
        let root = ecpa_core::unique_test_temp_path("cpa-asar-header-hash");
        let src = root.join("src");
        let out_asar = root.join("out/app.asar");
        fs::create_dir_all(&src).unwrap();
        fs::write(
            src.join("package.json"),
            r#"{"name":"antigravity","version":"2.36.0"}"#,
        )
        .unwrap();
        pack_asar(&src, &out_asar, None).unwrap();

        let (header, _) = read_asar_header(&out_asar).unwrap();
        let expected = format!("{:x}", Sha256::digest(serde_json::to_vec(&header).unwrap()));
        assert_eq!(header_sha256(&out_asar).unwrap(), expected);

        let corrupt_asar = root.join("out/corrupt.asar");
        let mut corrupt = Vec::new();
        corrupt.extend_from_slice(&4u32.to_le_bytes());
        corrupt.extend_from_slice(&16u32.to_le_bytes());
        corrupt.extend_from_slice(&12u32.to_le_bytes());
        corrupt.extend_from_slice(&u32::MAX.to_le_bytes());
        fs::write(&corrupt_asar, corrupt).unwrap();
        assert!(header_sha256(&corrupt_asar).is_err());

        let _ = fs::remove_dir_all(&root);
    }
}
