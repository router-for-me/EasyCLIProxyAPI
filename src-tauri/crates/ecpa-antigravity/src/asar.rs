//! Pure-Rust Electron ASAR archive reader, extractor, and packer.

use crate::StrErr;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

const PICKLE_SIZE_PREFIX: u32 = 4;
pub(crate) const IO_BUF_SIZE: usize = 256 * 1024;

pub(crate) fn copy_buffered(reader: &mut impl Read, writer: &mut impl Write, buf: &mut [u8]) -> std::io::Result<u64> {
    let mut total = 0u64;
    loop {
        let n = reader.read(buf)?;
        if n == 0 { return Ok(total); }
        writer.write_all(&buf[..n])?;
        total += n as u64;
    }
}

fn validate_entry_name(name: &str) -> Result<(), String> {
    if name.is_empty() || matches!(name, "." | "..") || name.contains(['/', '\\', '\0']) {
        return Err(format!("Unsafe ASAR entry name: {name:?}"));
    }
    Ok(())
}

fn validate_symlink_target(link: &str) -> Result<PathBuf, String> {
    if link.is_empty() || link.contains(['\\', '\0']) {
        return Err(format!("ASAR contains unsafe symlink target: {link:?}"));
    }
    let mut clean = PathBuf::new();
    for component in Path::new(link).components() {
        match component {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) | Component::ParentDir => {
                return Err(format!("ASAR contains unsafe symlink target: {link:?}"));
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(format!("ASAR contains unsafe symlink target: {link:?}"));
    }
    Ok(clean)
}

fn unpacked_root_for(asar_path: &Path) -> PathBuf { PathBuf::from(format!("{}.unpacked", asar_path.display())) }

fn ensure_parent(path: &Path) -> Result<(), String> {
    if let Some(p) = path.parent() { fs::create_dir_all(p).ctx("Failed to create parent directory")?; }
    Ok(())
}

fn read_header_bytes(file: &mut File) -> Result<(Vec<u8>, u64), String> {
    let mut hdr = [0u8; 16];
    file.read_exact(&mut hdr).ctx("Failed to read ASAR header integer")?;
    let u32_at = |i| u32::from_le_bytes(hdr[i..i + 4].try_into().unwrap());
    let (prefix, header_size, payload, json_len) = (u32_at(0), u32_at(4), u32_at(8), u32_at(12) as usize);
    if prefix != PICKLE_SIZE_PREFIX { return Err(format!("Unsupported ASAR size pickle header length: {prefix}")); }
    if payload < 4 || header_size < payload { return Err("Corrupt ASAR header pickle dimensions".into()); }
    if json_len > 128 * 1024 * 1024 || json_len as u32 > payload - 4 { return Err("ASAR header JSON length is out of bounds".into()); }
    let mut json_bytes = vec![0u8; json_len];
    file.read_exact(&mut json_bytes).ctx("Failed to read ASAR header JSON")?;
    Ok((json_bytes, 8u64 + u64::from(header_size)))
}

fn open_asar_header(asar_path: &Path) -> Result<(File, Value, u64), String> {
    let mut file = File::open(asar_path).path_ctx("open ASAR", asar_path)?;
    let (json_bytes, data_offset) = read_header_bytes(&mut file)?;
    Ok((file, serde_json::from_slice(&json_bytes).ctx("Failed to parse ASAR header JSON")?, data_offset))
}

#[cfg(test)]
pub(crate) fn read_asar_header(asar_path: &Path) -> Result<(Value, u64), String> {
    open_asar_header(asar_path).map(|(_, h, o)| (h, o))
}

pub(crate) fn header_sha256(asar_path: &Path) -> Result<String, String> {
    let mut file = File::open(asar_path).path_ctx("open ASAR", asar_path)?;
    Ok(format!("{:x}", Sha256::digest(&read_header_bytes(&mut file)?.0)))
}

fn entry_size_offset(entry: &Value, label: &str) -> Result<(u64, u64), String> {
    let size = entry.get("size").and_then(Value::as_u64).ok_or_else(|| format!("ASAR entry '{label}' is missing size"))?;
    let offset = entry.get("offset").and_then(Value::as_str).and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("ASAR entry '{label}' is missing offset"))?;
    Ok((size, offset))
}

pub(crate) fn read_asar_file(asar_path: &Path, relative_posix: &str) -> Result<Vec<u8>, String> {
    if relative_posix.is_empty() || relative_posix.starts_with('/') || relative_posix.contains(['\\', '\0']) {
        return Err(format!("Unsafe ASAR entry path: {relative_posix:?}"));
    }
    let (mut file, header, data_offset) = open_asar_header(asar_path)?;
    let mut current = &header;
    let mut rel_path = PathBuf::new();
    for seg in relative_posix.split('/') {
        validate_entry_name(seg)?;
        rel_path.push(seg);
        current = current.get("files").and_then(Value::as_object).and_then(|f| f.get(seg))
            .ok_or_else(|| format!("Entry '{relative_posix}' not found in ASAR"))?;
    }
    if current.get("unpacked").and_then(Value::as_bool) == Some(true) {
        return fs::read(unpacked_root_for(asar_path).join(&rel_path)).ctx(&format!("Failed to read unpacked ASAR entry '{relative_posix}'"));
    }
    let (size, offset) = entry_size_offset(current, relative_posix)?;
    let seek_pos = data_offset
        .checked_add(offset)
        .ok_or_else(|| format!("ASAR entry '{relative_posix}' offset overflow"))?;
    file.seek(SeekFrom::Start(seek_pos)).ctx(&format!("Failed to seek ASAR entry '{relative_posix}'"))?;
    let mut buf = vec![0u8; size as usize];
    file.read_exact(&mut buf).ctx(&format!("Failed to read ASAR entry '{relative_posix}'"))?;
    Ok(buf)
}

pub(crate) fn extract_asar(asar_path: &Path, dest_dir: &Path) -> Result<(), String> {
    let (mut archive, header, data_offset) = open_asar_header(asar_path)?;
    fs::create_dir_all(dest_dir).path_ctx("create ASAR extract directory", dest_dir)?;
    let (unpacked_root, mut copy_buf) = (unpacked_root_for(asar_path), vec![0u8; IO_BUF_SIZE]);
    struct Ctx<'a> { dest: &'a Path, unpacked: &'a Path, archive: &'a mut File, data_offset: u64, buf: &'a mut [u8] }

    fn walk(node: &Value, rel_dir: &Path, cx: &mut Ctx<'_>) -> Result<(), String> {
        for (name, entry) in node.get("files").and_then(Value::as_object).into_iter().flatten() {
            validate_entry_name(name)?;
            let (rel_path, out_path) = (rel_dir.join(name), cx.dest.join(rel_dir).join(name));
            if entry.get("files").is_some() {
                fs::create_dir_all(&out_path).path_ctx("create directory", &out_path)?;
                walk(entry, &rel_path, cx)?;
                continue;
            }
            ensure_parent(&out_path)?;
            if let Some(link) = entry.get("link").and_then(Value::as_str) {
                let clean_link = validate_symlink_target(link)?;
                #[cfg(unix)] let _ = std::os::unix::fs::symlink(&clean_link, &out_path);
                #[cfg(windows)] if cx.dest.join(&clean_link).is_file() { let _ = fs::copy(cx.dest.join(&clean_link), &out_path); }
                continue;
            }
            if entry.get("unpacked").and_then(Value::as_bool) == Some(true) {
                let src = cx.unpacked.join(&rel_path);
                if src.is_file() { fs::copy(&src, &out_path).path_ctx("copy unpacked ASAR file", &src)?; }
                continue;
            }
            let rel_label = rel_path.display().to_string();
            let (size, offset) = entry_size_offset(entry, &rel_label)?;
            let seek_pos = cx.data_offset
                .checked_add(offset)
                .ok_or_else(|| format!("ASAR entry '{rel_label}' offset overflow"))?;
            cx.archive.seek(SeekFrom::Start(seek_pos)).ctx("Failed to seek ASAR file")?;
            let mut out_file = File::create(&out_path).path_ctx("create extracted file", &out_path)?;
            let copied = copy_buffered(&mut Read::by_ref(cx.archive).take(size), &mut out_file, cx.buf)
                .ctx(&format!("Failed to extract ASAR file '{rel_label}'"))?;
            if copied != size { return Err(format!("Truncated ASAR entry '{rel_label}': expected {size} bytes, read {copied}")); }
            #[cfg(unix)]
            if entry.get("executable").and_then(Value::as_bool) == Some(true) {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&out_path, fs::Permissions::from_mode(0o755));
            }
        }
        Ok(())
    }

    let mut cx = Ctx { dest: dest_dir, unpacked: &unpacked_root, archive: &mut archive, data_offset, buf: &mut copy_buf };
    walk(&header, Path::new(""), &mut cx)
}

fn should_unpack(rel_posix: &str, prefix: Option<&str>) -> bool {
    prefix.map(|p| p.trim_matches('/')).filter(|p| !p.is_empty())
        .is_some_and(|clean| rel_posix.strip_prefix(clean).is_some_and(|r| r.is_empty() || r.starts_with('/')))
}

pub(crate) fn pack_asar(src_dir: &Path, dest_asar: &Path, unpack_dir: Option<&str>) -> Result<(), String> {
    let unpacked_root = unpacked_root_for(dest_asar);
    struct PackCtx<'a> { unpack_dir: Option<&'a str>, unpacked_root: &'a Path, payload: Vec<PathBuf>, next_offset: u64 }

    fn build_files_map(dir: &Path, rel_posix: &str, cx: &mut PackCtx<'_>) -> Result<Map<String, Value>, String> {
        let mut sorted = BTreeMap::new();
        for entry in fs::read_dir(dir).path_ctx("read directory for ASAR pack", dir)? {
            let entry = entry.ctx("Failed to iterate directory entry")?;
            sorted.insert(entry.file_name().to_string_lossy().into_owned(), entry.path());
        }
        let mut files_map = Map::new();
        for (name, path) in sorted {
            let child_rel = if rel_posix.is_empty() { name.clone() } else { format!("{rel_posix}/{name}") };
            let meta = fs::symlink_metadata(&path).path_ctx("stat", &path)?;
            if meta.is_dir() {
                let mut obj = Map::new();
                obj.insert("files".into(), Value::Object(build_files_map(&path, &child_rel, cx)?));
                if should_unpack(&child_rel, cx.unpack_dir) { obj.insert("unpacked".into(), Value::Bool(true)); }
                files_map.insert(name, Value::Object(obj));
            } else if meta.is_file() {
                let (size, mut obj) = (meta.len(), Map::new());
                obj.insert("size".into(), Value::from(size));
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if meta.permissions().mode() & 0o111 != 0 { obj.insert("executable".into(), Value::Bool(true)); }
                }
                if should_unpack(&child_rel, cx.unpack_dir) {
                    obj.insert("unpacked".into(), Value::Bool(true));
                    let target = cx.unpacked_root.join(&child_rel);
                    ensure_parent(&target)?;
                    fs::copy(&path, &target).path_ctx("copy unpacked file", &path)?;
                } else {
                    obj.insert("offset".into(), Value::String(cx.next_offset.to_string()));
                    cx.next_offset += size;
                    cx.payload.push(path);
                }
                files_map.insert(name, Value::Object(obj));
            }
        }
        Ok(files_map)
    }

    let mut cx = PackCtx { unpack_dir, unpacked_root: &unpacked_root, payload: Vec::new(), next_offset: 0 };
    let header_json = serde_json::to_vec(&serde_json::json!({ "files": build_files_map(src_dir, "", &mut cx)? }))
        .ctx("Failed to serialize ASAR header")?;
    let json_len = u32::try_from(header_json.len()).map_err(|_| "ASAR header JSON exceeds u32 length".to_string())?;
    let padding = (4 - (header_json.len() % 4)) % 4;
    let payload_len = json_len + padding as u32 + 4;
    let header_size = payload_len + 4;

    ensure_parent(dest_asar)?;
    let mut out = BufWriter::with_capacity(IO_BUF_SIZE, File::create(dest_asar).path_ctx("create ASAR", dest_asar)?);
    let mut preamble = [0u8; 16];
    for (i, v) in [PICKLE_SIZE_PREFIX, header_size, payload_len, json_len].into_iter().enumerate() {
        preamble[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    out.write_all(&preamble).and_then(|_| out.write_all(&header_json)).and_then(|_| out.write_all(&[0u8; 4][..padding]))
        .ctx("Failed to write ASAR header")?;
    let mut copy_buf = vec![0u8; IO_BUF_SIZE];
    for path in cx.payload {
        copy_buffered(&mut File::open(&path).path_ctx("read file for ASAR pack", &path)?, &mut out, &mut copy_buf)
            .path_ctx("append to ASAR", &path)?;
    }
    out.flush().path_ctx("flush ASAR", dest_asar)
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

    fn write_raw_asar(path: &Path, header: &Value, payload: &[u8]) {
        let header_json = serde_json::to_vec(header).unwrap();
        let json_len = header_json.len() as u32;
        let padding = (4 - (header_json.len() % 4)) % 4;
        let payload_len = json_len + padding as u32 + 4;
        let header_size = payload_len + 4;
        ensure_parent(path).unwrap();
        let mut out = File::create(path).unwrap();
        for v in [PICKLE_SIZE_PREFIX, header_size, payload_len, json_len] {
            out.write_all(&v.to_le_bytes()).unwrap();
        }
        out.write_all(&header_json).unwrap();
        out.write_all(&[0u8; 4][..padding]).unwrap();
        out.write_all(payload).unwrap();
    }

    #[test]
    fn asar_rejects_symlink_traversal_absolute_unpacked_paths_and_offset_overflow() {
        let root = ecpa_core::unique_test_temp_path("cpa-asar-security");
        let extracted = root.join("extracted");

        // 1. Symlink traversal with parent dir, absolute path, and backslash must fail.
        for bad_link in ["../../secret.txt", "sub/../../secret.txt", "/etc/passwd", "a\\b", ""] {
            let asar = root.join("symlink.asar");
            write_raw_asar(&asar, &serde_json::json!({ "files": { "evil": { "link": bad_link } } }), b"");
            assert!(
                extract_asar(&asar, &extracted).is_err(),
                "expected extract_asar to reject symlink target {bad_link:?}"
            );
        }

        // 2. Leading slash in read_asar_file must not bypass unpacked root via Path::join.
        let unpacked_asar = root.join("unpacked.asar");
        write_raw_asar(
            &unpacked_asar,
            &serde_json::json!({ "files": { "etc": { "files": { "hosts": { "size": 1, "unpacked": true } } } } }),
            b"",
        );
        assert!(read_asar_file(&unpacked_asar, "/etc/hosts").is_err());
        assert!(read_asar_file(&unpacked_asar, "").is_err());
        assert!(read_asar_file(&unpacked_asar, "/").is_err());

        // 3. u64::MAX offset must return an error instead of overflowing/panicking.
        let overflow_asar = root.join("overflow.asar");
        write_raw_asar(
            &overflow_asar,
            &serde_json::json!({ "files": { "big.txt": { "size": 4, "offset": u64::MAX.to_string() } } }),
            b"abcd",
        );
        assert!(read_asar_file(&overflow_asar, "big.txt").is_err());
        assert!(extract_asar(&overflow_asar, &extracted).is_err());

        let _ = fs::remove_dir_all(&root);
    }
}
