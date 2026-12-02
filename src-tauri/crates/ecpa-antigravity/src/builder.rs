//! Isolated Antigravity CPA copy detector, Electron runtime manager, and builder.
//!
//! Strictly NEVER modifies the original Antigravity installation or its user profile.
//! All build operations happen inside a staging directory under the configured output root.

use super::{asar, binary_patch, js_patch};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use zip::ZipArchive;

pub(crate) const EXPECTED_ELECTRON_VERSION: &str = "44.9.1";
pub(crate) const DISPLAY_NAME: &str = "Antigravity CPA";
pub(crate) const BUILD_METADATA_FILE: &str = ".ecpa-antigravity-build.json";
const MACOS_BUNDLE_IDENTIFIER: &str = "com.ecpa.antigravity";
const MACOS_URL_SCHEME: &str = "ecpa-agy";
const STOCK_ELECTRON_EXECUTABLE: &str = "Electron";

#[cfg(target_os = "windows")]
pub(crate) const ELECTRON_ARCHIVE_NAME: &str = "electron-v44.9.1-win32-x64.zip";
#[cfg(target_os = "macos")]
pub(crate) const ELECTRON_ARCHIVE_NAME: &str = "electron-v44.9.1-darwin-arm64.zip";
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub(crate) const ELECTRON_ARCHIVE_NAME: &str = "electron-v44.9.1-linux-x64.zip";

pub(crate) const ELECTRON_CHECKSUMS_FILE: &str = "electron-44.9.1-SHASUMS256.txt";
const ELECTRON_RELEASE_BASE: &str =
    "https://github.com/electron/electron/releases/download/v44.9.1";

struct WindowsVerifiedHashes {
    version: &'static str,
    app_asar: &'static str,
    language_server: &'static str,
    unpacked_tree: &'static str,
}

const WINDOWS_VERIFIED_VERSIONS: &[WindowsVerifiedHashes] = &[
    WindowsVerifiedHashes {
        version: "2.35.1",
        app_asar: "9f0aad7274795d7fbde04931d96b348dcfc5f3d81d7373e6b70aeb09307442df",
        language_server: "73ce9a2405b455a93d1f13db2ae555da50406110217a349b6dd85c377fbdb9d1",
        unpacked_tree: "6e7ec1d5d3ec795c1690199398b7f8f54527939fe96966de786fc54628f88ecb",
    },
    WindowsVerifiedHashes {
        version: "2.35.2",
        app_asar: "e057115571cf5085406d20f2427a5afac272b712ec84332c7157da0113d4b2d0",
        language_server: "fcdf7454007c6edc8162e601628c28cc1e6f575be849f329bb864c41ba6e6b02",
        unpacked_tree: "6e7ec1d5d3ec795c1690199398b7f8f54527939fe96966de786fc54628f88ecb",
    },
    WindowsVerifiedHashes {
        version: "2.36.0",
        app_asar: "d2bc25eab00f2ff6f14395e45f13347eef605af5a63f28db7edbfd2ab42a7571",
        language_server: "a8895eeba5c358b02ef369ce239e334aa4627b2a4e95763497b5242e098ebdee",
        unpacked_tree: "6e7ec1d5d3ec795c1690199398b7f8f54527939fe96966de786fc54628f88ecb",
    },
];

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SourceInspection {
    pub path: String,
    pub exists: bool,
    pub version: Option<String>,
    pub supported_version: bool,
    pub hash_verified: bool,
    pub message: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ElectronCacheStatus {
    pub expected_version: String,
    pub archive_name: String,
    pub archive_path: String,
    pub checksums_path: String,
    pub archive_exists: bool,
    pub checksums_exists: bool,
    pub verified: bool,
    pub size_bytes: Option<u64>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BuildMetadata {
    pub version: String,
    pub source_path: String,
    pub built_at: String,
    pub executable_path: String,
    pub bridge_config_path: String,
    pub login_isolated: bool,
    pub context_cap_lifted: bool,
    pub renderer_patched: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BuiltCopyStatus {
    pub output_dir: String,
    pub built: bool,
    pub executable_path: String,
    pub running: bool,
    pub metadata: Option<BuildMetadata>,
}

pub(crate) fn platform_supported() -> bool {
    cfg!(any(
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "macos", target_arch = "aarch64")
    ))
}

pub(crate) fn default_source_path() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(local).join("Programs").join("antigravity");
        }
        dirs::home_dir()
            .unwrap_or_default()
            .join("AppData")
            .join("Local")
            .join("Programs")
            .join("antigravity")
    }
    #[cfg(target_os = "macos")]
    {
        PathBuf::from("/Applications/Antigravity.app")
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        PathBuf::from("/opt/antigravity")
    }
}

pub(crate) fn default_output_dir(bridge_root: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        bridge_root.join("dist").join(format!("{DISPLAY_NAME}.app"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        bridge_root.join("dist").join(DISPLAY_NAME)
    }
}

pub(crate) fn executable_path_for(output_dir: &Path) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        output_dir.join(format!("{DISPLAY_NAME}.exe"))
    }
    #[cfg(target_os = "macos")]
    {
        output_dir.join("Contents").join("MacOS").join(DISPLAY_NAME)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        output_dir.join(DISPLAY_NAME)
    }
}

pub(crate) fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file =
        File::open(path).map_err(|e| format!("Failed to open '{}' for SHA-256: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("Failed to read '{}' for SHA-256: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn tree_sha256(root: &Path) -> Result<String, String> {
    let mut files = Vec::new();
    fn collect(dir: &Path, base: &Path, out: &mut Vec<(Vec<String>, PathBuf)>) -> Result<(), String> {
        for entry in fs::read_dir(dir)
            .map_err(|e| format!("Failed to read directory '{}': {e}", dir.display()))?
        {
            let entry = entry.map_err(|e| format!("Failed to inspect directory entry: {e}"))?;
            let path = entry.path();
            if path.is_dir() {
                collect(&path, base, out)?;
            } else if path.is_file() {
                let rel = path.strip_prefix(base).unwrap();
                let key: Vec<String> = rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
                    .collect();
                out.push((key, path));
            }
        }
        Ok(())
    }
    collect(root, root, &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut hasher = Sha256::new();
    for (_, path) in files {
        let rel = path.strip_prefix(root).unwrap();
        let rel_posix = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        hasher.update(rel_posix.as_bytes());
        hasher.update([0u8]);
        let hex_digest = sha256_file(&path)?;
        let digest_bytes: Vec<u8> = (0..hex_digest.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex_digest[i..i + 2], 16).unwrap())
            .collect();
        hasher.update(&digest_bytes);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn read_package_version_from_asar(asar_path: &Path) -> Result<Option<String>, String> {
    let bytes = asar::read_asar_file(asar_path, "package.json")?;
    let parsed: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("Invalid package.json in app.asar: {e}"))?;
    Ok(parsed
        .get("version")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string))
}

/// Strictly read-only inspection of an official Antigravity installation directory.
pub(crate) fn inspect_source(source: &Path) -> SourceInspection {
    let path_str = source.to_string_lossy().into_owned();
    let resources = if cfg!(target_os = "macos") {
        source.join("Contents").join("Resources")
    } else {
        source.join("resources")
    };
    let app_asar = resources.join("app.asar");
    let ls_bin = if cfg!(target_os = "macos") {
        resources.join("bin").join("language_server")
    } else {
        resources.join("bin").join("language_server.exe")
    };
    if !app_asar.is_file() || !ls_bin.is_file() {
        return SourceInspection {
            path: path_str,
            exists: false,
            version: None,
            supported_version: false,
            hash_verified: false,
            message: Some("Antigravity resources/app.asar or language_server not found at this path.".to_string()),
        };
    }

    let version = match read_package_version_from_asar(&app_asar) {
        Ok(v) => v,
        Err(err) => {
            return SourceInspection {
                path: path_str,
                exists: true,
                version: None,
                supported_version: false,
                hash_verified: false,
                message: Some(err),
            }
        }
    };

    let supported = version
        .as_deref()
        .is_some_and(|v| binary_patch::SUPPORTED_VERSIONS.contains(&v));

    if cfg!(target_os = "windows") {
        let verified = verify_windows_source_hashes(source).is_ok();
        let message = if !supported {
            Some(format!(
                "Detected Antigravity {}, supported versions are {}.",
                version.as_deref().unwrap_or("unknown"),
                binary_patch::SUPPORTED_VERSIONS.join(", ")
            ))
        } else if !verified {
            Some("Detected supported version, but SHA-256 differs from the recorded official Windows build.".to_string())
        } else {
            None
        };
        SourceInspection {
            path: path_str,
            exists: true,
            version,
            supported_version: supported,
            hash_verified: verified,
            message,
        }
    } else {
        SourceInspection {
            path: path_str,
            exists: true,
            version,
            supported_version: supported,
            hash_verified: supported,
            message: if supported {
                None
            } else {
                Some(format!(
                    "Supported versions are {}.",
                    binary_patch::SUPPORTED_VERSIONS.join(", ")
                ))
            },
        }
    }
}

pub(crate) fn verify_windows_source_hashes(source: &Path) -> Result<String, String> {
    let resources = source.join("resources");
    let asar_path = resources.join("app.asar");
    let asar_hash = sha256_file(&asar_path)?;
    let entry = WINDOWS_VERIFIED_VERSIONS
        .iter()
        .find(|item| item.app_asar == asar_hash)
        .ok_or_else(|| {
            "resources\\app.asar does not match a supported official Windows x64 SHA-256".to_string()
        })?;
    let ls_path = resources.join("bin").join("language_server.exe");
    let ls_hash = sha256_file(&ls_path)?;
    if ls_hash != entry.language_server {
        return Err(format!(
            "resources\\bin\\language_server.exe SHA-256 mismatch: expected {}, found {ls_hash}",
            entry.language_server
        ));
    }
    let bin_dir = resources.join("bin");
    let mut key_bin_files = Vec::new();
    for item in fs::read_dir(&bin_dir)
        .map_err(|e| format!("Failed to read resources\\bin: {e}"))?
    {
        let item = item.map_err(|e| format!("Failed to read resources\\bin entry: {e}"))?;
        let path = item.path();
        if path.is_file() {
            if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
                if matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "exe" | "cmd" | "bat" | "ps1" | "js"
                ) {
                    key_bin_files.push(item.file_name().to_string_lossy().into_owned());
                }
            }
        }
    }
    key_bin_files.sort();
    if key_bin_files != vec!["language_server.exe".to_string()] {
        return Err(format!(
            "resources\\bin contains unexpected executable files: {key_bin_files:?}"
        ));
    }
    let unpacked = resources.join("app.asar.unpacked");
    if !unpacked.is_dir() {
        return Err("Missing official directory: resources\\app.asar.unpacked".to_string());
    }
    let unpacked_hash = tree_sha256(&unpacked)?;
    if unpacked_hash != entry.unpacked_tree {
        return Err(format!(
            "resources\\app.asar.unpacked SHA-256 tree mismatch: expected {}, found {unpacked_hash}",
            entry.unpacked_tree
        ));
    }
    Ok(entry.version.to_string())
}

pub(crate) fn verify_electron_archive(archive: &Path, checksums: &Path) -> Result<(), String> {
    let archive_name = archive
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| "Invalid Electron archive filename".to_string())?;
    let content = fs::read_to_string(checksums)
        .map_err(|e| format!("Failed to read Electron checksums '{}': {e}", checksums.display()))?;
    let mut matches = Vec::new();
    for line in content.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() == 2 && fields[1].trim_start_matches('*') == archive_name {
            matches.push(fields[0].to_ascii_lowercase());
        }
    }
    if matches.len() != 1 {
        return Err(format!(
            "Electron checksum manifest has no unique entry for {archive_name}"
        ));
    }
    let actual = sha256_file(archive)?;
    if actual != matches[0] {
        return Err(format!(
            "Electron archive SHA-256 mismatch: expected {}, found {actual}",
            matches[0]
        ));
    }
    Ok(())
}

pub(crate) fn inspect_electron_cache(
    cache_dir: &Path,
    archive_override: Option<&Path>,
) -> ElectronCacheStatus {
    let archive_path = archive_override
        .map(PathBuf::from)
        .unwrap_or_else(|| cache_dir.join(ELECTRON_ARCHIVE_NAME));
    let checksums_path = archive_path
        .parent()
        .unwrap_or(cache_dir)
        .join(ELECTRON_CHECKSUMS_FILE);
    let archive_exists = archive_path.is_file();
    let checksums_exists = checksums_path.is_file();
    let size_bytes = fs::metadata(&archive_path).ok().map(|m| m.len());
    let (verified, error) = if archive_exists && checksums_exists {
        match verify_electron_archive(&archive_path, &checksums_path) {
            Ok(()) => (true, None),
            Err(e) => (false, Some(e)),
        }
    } else {
        (false, None)
    };
    ElectronCacheStatus {
        expected_version: EXPECTED_ELECTRON_VERSION.to_string(),
        archive_name: ELECTRON_ARCHIVE_NAME.to_string(),
        archive_path: archive_path.to_string_lossy().into_owned(),
        checksums_path: checksums_path.to_string_lossy().into_owned(),
        archive_exists,
        checksums_exists,
        verified,
        size_bytes,
        error,
    }
}

pub(crate) async fn download_electron_runtime(
    cache_dir: &Path,
    mirror_prefix: Option<&str>,
) -> Result<ElectronCacheStatus, String> {
    fs::create_dir_all(cache_dir)
        .map_err(|e| format!("Failed to create Electron cache directory: {e}"))?;
    let checksums_url = format!("{ELECTRON_RELEASE_BASE}/SHASUMS256.txt");
    let archive_url = format!("{ELECTRON_RELEASE_BASE}/{ELECTRON_ARCHIVE_NAME}");

    let apply_mirror = |url: &str| match mirror_prefix.map(str::trim).filter(|s| !s.is_empty()) {
        Some(prefix) => format!("{prefix}{url}"),
        None => url.to_string(),
    };

    let client = reqwest::Client::builder()
        .user_agent(ecpa_core::app_user_agent())
        .build()
        .map_err(|e| format!("Failed to create download client: {e}"))?;

    // 1. Download SHASUMS256.txt
    let checksums_path = cache_dir.join(ELECTRON_CHECKSUMS_FILE);
    let checksums_resp = client
        .get(apply_mirror(&checksums_url))
        .send()
        .await
        .map_err(|e| format!("Failed to download Electron SHASUMS256.txt: {e}"))?;
    if !checksums_resp.status().is_success() {
        return Err(format!(
            "Failed to download Electron SHASUMS256.txt: HTTP {}",
            checksums_resp.status().as_u16()
        ));
    }
    let checksums_bytes = checksums_resp
        .bytes()
        .await
        .map_err(|e| format!("Failed to read Electron SHASUMS256.txt: {e}"))?;
    ecpa_core::write_bytes_atomically(&checksums_path, &checksums_bytes)?;

    // 2. Download Electron zip to .tmp and verify SHA-256 before moving into place
    let archive_path = cache_dir.join(ELECTRON_ARCHIVE_NAME);
    let tmp_path = cache_dir.join(format!("{ELECTRON_ARCHIVE_NAME}.tmp"));
    let resp = client
        .get(apply_mirror(&archive_url))
        .send()
        .await
        .map_err(|e| format!("Failed to download {ELECTRON_ARCHIVE_NAME}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "Failed to download {ELECTRON_ARCHIVE_NAME}: HTTP {}",
            resp.status().as_u16()
        ));
    }
    {
        let mut out = File::create(&tmp_path)
            .map_err(|e| format!("Failed to create temporary Electron archive: {e}"))?;
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let data = chunk.map_err(|e| format!("Electron archive download interrupted: {e}"))?;
            out.write_all(&data)
                .map_err(|e| format!("Failed to write Electron archive: {e}"))?;
        }
        out.flush()
            .map_err(|e| format!("Failed to flush Electron archive: {e}"))?;
    }

    // Verify against SHASUMS256.txt by temporarily validating the expected filename entry
    let tmp_name_check = {
        let content = fs::read_to_string(&checksums_path)
            .map_err(|e| format!("Failed to read downloaded checksums: {e}"))?;
        let expected = content
            .lines()
            .filter_map(|line| {
                let mut parts = line.split_whitespace();
                let hash = parts.next()?;
                let name = parts.next()?.trim_start_matches('*');
                (name == ELECTRON_ARCHIVE_NAME).then(|| hash.to_ascii_lowercase())
            })
            .next()
            .ok_or_else(|| format!("SHASUMS256.txt has no entry for {ELECTRON_ARCHIVE_NAME}"))?;
        let actual = sha256_file(&tmp_path)?;
        if actual != expected {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!(
                "Downloaded {ELECTRON_ARCHIVE_NAME} SHA-256 mismatch: expected {expected}, got {actual}"
            ));
        }
        Ok::<(), String>(())
    };
    tmp_name_check?;
    if archive_path.exists() {
        let _ = fs::remove_file(&archive_path);
    }
    fs::rename(&tmp_path, &archive_path)
        .map_err(|e| format!("Failed to commit downloaded Electron archive: {e}"))?;
    Ok(inspect_electron_cache(cache_dir, None))
}

/// Extracts an archive whose entries all stay inside `dest_dir`.
///
/// Symbolic links are created after every other entry, so no entry can be written through
/// a link supplied by the archive.
fn extract_zip_safely(archive_path: &Path, dest_dir: &Path) -> Result<(), String> {
    let file = File::open(archive_path)
        .map_err(|e| format!("Failed to open ZIP '{}': {e}", archive_path.display()))?;
    let mut zip = ZipArchive::new(file)
        .map_err(|e| format!("Invalid ZIP archive '{}': {e}", archive_path.display()))?;
    fs::create_dir_all(dest_dir)
        .map_err(|e| format!("Failed to create extract directory '{}': {e}", dest_dir.display()))?;
    let canonical_dest = fs::canonicalize(dest_dir)
        .map_err(|e| format!("Failed to canonicalize extract directory: {e}"))?;
    #[cfg(unix)]
    let mut pending_symlinks: Vec<(PathBuf, String)> = Vec::new();

    for i in 0..zip.len() {
        let mut entry = zip
            .by_index(i)
            .map_err(|e| format!("Failed to read ZIP entry #{i}: {e}"))?;
        let Some(enclosed) = entry.enclosed_name() else {
            return Err(format!(
                "Electron archive contains an unsafe path: {:?}",
                entry.name()
            ));
        };
        let target = canonical_dest.join(&enclosed);
        if entry.is_dir() {
            fs::create_dir_all(&target)
                .map_err(|e| format!("Failed to create extracted directory: {e}"))?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create parent directory: {e}"))?;
        }
        #[cfg(unix)]
        if entry.is_symlink() {
            let mut link_target = String::new();
            entry.read_to_string(&mut link_target).map_err(|e| {
                format!("Failed to read symlink target '{}': {e}", target.display())
            })?;
            let link_directory = enclosed
                .parent()
                .map(Path::new)
                .unwrap_or_else(|| Path::new(""));
            if !symlink_target_stays_inside(link_directory, &link_target) {
                return Err(format!(
                    "Electron archive contains a symlink escaping the extract directory: {:?}",
                    entry.name()
                ));
            }
            pending_symlinks.push((target, link_target));
            continue;
        }
        let mut out = File::create(&target)
            .map_err(|e| format!("Failed to create extracted file '{}': {e}", target.display()))?;
        std::io::copy(&mut entry, &mut out)
            .map_err(|e| format!("Failed to extract '{}': {e}", target.display()))?;
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&target, fs::Permissions::from_mode(mode));
        }
    }
    #[cfg(unix)]
    for (target, link_target) in pending_symlinks {
        symlink(&link_target, &target).map_err(|e| {
            format!(
                "Failed to create extracted symlink '{}': {e}",
                target.display()
            )
        })?;
    }
    Ok(())
}

/// Checks that a zip symlink target is relative and does not leave the extract directory
/// lexically, where `link_directory` is the symlink's own directory relative to that root.
/// Entries are never written through archive symlinks, so this keeps every link the archive
/// creates inside the extract directory.
#[cfg(unix)]
fn symlink_target_stays_inside(link_directory: &Path, link_target: &str) -> bool {
    let mut depth = link_directory
        .components()
        .filter(|component| matches!(component, std::path::Component::Normal(_)))
        .count();
    for component in Path::new(link_target).components() {
        match component {
            std::path::Component::Normal(_) => depth += 1,
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
            }
            _ => return false,
        }
    }
    true
}

pub(crate) struct BuildIsolatedCopyArgs<'a> {
    pub source_dir: &'a Path,
    pub electron_archive: &'a Path,
    pub electron_checksums: &'a Path,
    pub output_dir: &'a Path,
    pub bridge_config_path: &'a Path,
    pub diagnostics_dir: &'a Path,
    pub profile_dir: &'a Path,
    pub skip_strict_source_hashes: bool,
    pub skip_binary_patch: bool,
    pub skip_codesign: bool,
}

/// Builds an isolated Windows x64 Antigravity CPA copy into `output_dir` atomically.
///
/// Strictly read-only on `source_dir`; all work happens in a sibling temporary directory.
pub(crate) fn build_isolated_windows_copy(
    args: &BuildIsolatedCopyArgs<'_>,
) -> Result<BuildMetadata, String> {
    if !args.source_dir.is_dir() {
        return Err(format!(
            "Antigravity source directory does not exist: {}",
            args.source_dir.display()
        ));
    }
    let original_resources = args.source_dir.join("resources");
    let original_asar = original_resources.join("app.asar");
    let original_server = original_resources.join("bin").join("language_server.exe");
    if !original_asar.is_file() || !original_server.is_file() {
        return Err(
            "Source directory is missing resources\\app.asar or resources\\bin\\language_server.exe"
                .to_string(),
        );
    }

    if is_isolated_copy_running(&executable_path_for(args.output_dir)) {
        return Err("Please close Antigravity CPA before rebuilding its copy.".to_string());
    }
    verify_electron_archive(args.electron_archive, args.electron_checksums)?;

    let verified_version = if args.skip_strict_source_hashes {
        read_package_version_from_asar(&original_asar)?
            .ok_or_else(|| "app.asar package.json is missing version".to_string())?
    } else {
        verify_windows_source_hashes(args.source_dir)?
    };

    let parent = args
        .output_dir
        .parent()
        .ok_or_else(|| "Invalid output directory".to_string())?;
    fs::create_dir_all(parent)
        .map_err(|e| format!("Failed to create output parent directory: {e}"))?;

    let staging_root = parent.join(format!(
        ".ecpa-antigravity-build-{}",
        uuid::Uuid::new_v4().simple()
    ));
    fs::create_dir_all(&staging_root)
        .map_err(|e| format!("Failed to create build staging directory: {e}"))?;

    let result = (|| -> Result<BuildMetadata, String> {
        let app_root = staging_root.join("app");
        asar::extract_asar(&original_asar, &app_root)?;

        let pkg_raw = fs::read_to_string(app_root.join("package.json"))
            .map_err(|e| format!("Failed to read extracted package.json: {e}"))?;
        let pkg: serde_json::Value = serde_json::from_str(&pkg_raw)
            .map_err(|e| format!("Failed to parse extracted package.json: {e}"))?;
        let pkg_version = pkg
            .get("version")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        if pkg_version != verified_version {
            return Err(format!(
                "app.asar package version {pkg_version:?} does not match verified source {verified_version:?}"
            ));
        }

        let staged = staging_root.join("staged");
        extract_zip_safely(args.electron_archive, &staged)?;
        let electron_ver = fs::read_to_string(staged.join("version"))
            .map_err(|e| format!("Electron archive is missing version file: {e}"))?;
        let trimmed_ver = electron_ver.trim();
        if trimmed_ver != EXPECTED_ELECTRON_VERSION
            && trimmed_ver != format!("v{EXPECTED_ELECTRON_VERSION}")
        {
            return Err(format!(
                "Expected Electron {EXPECTED_ELECTRON_VERSION}, found {trimmed_ver:?}"
            ));
        }
        let electron_exe = staged.join("electron.exe");
        if !electron_exe.is_file() {
            return Err("Electron archive does not contain electron.exe".to_string());
        }
        let target_exe = staged.join(format!("{DISPLAY_NAME}.exe"));
        fs::rename(&electron_exe, &target_exe)
            .map_err(|e| format!("Failed to rename electron.exe: {e}"))?;

        let resources = staged.join("resources");
        fs::create_dir_all(resources.join("bin"))
            .map_err(|e| format!("Failed to create staged resources/bin: {e}"))?;
        let default_app = resources.join("default_app.asar");
        if default_app.exists() {
            let _ = fs::remove_file(&default_app);
        }
        let staged_server = resources.join("bin").join("language_server.exe");
        fs::copy(&original_server, &staged_server)
            .map_err(|e| format!("Failed to copy language_server.exe to staging: {e}"))?;

        js_patch::install_bridge_runtime(
            &app_root,
            args.bridge_config_path,
            args.diagnostics_dir,
            args.profile_dir,
        )?;

        let patch_report = if args.skip_binary_patch {
            binary_patch::BinaryPatchReport {
                login_isolated: false,
                context_cap_lifted: false,
                renderer_patched: false,
                pe_signature_stripped: false,
            }
        } else {
            binary_patch::patch_windows_x64_language_server(&staged_server, &verified_version)?
        };

        asar::pack_asar(
            &app_root,
            &resources.join("app.asar"),
            Some("node_modules/chrome-devtools-mcp"),
        )?;

        let metadata = BuildMetadata {
            version: verified_version.clone(),
            source_path: args.source_dir.to_string_lossy().into_owned(),
            built_at: chrono::Utc::now().to_rfc3339(),
            executable_path: executable_path_for(args.output_dir)
                .to_string_lossy()
                .into_owned(),
            bridge_config_path: args.bridge_config_path.to_string_lossy().into_owned(),
            login_isolated: patch_report.login_isolated,
            context_cap_lifted: patch_report.context_cap_lifted,
            renderer_patched: patch_report.renderer_patched,
        };
        fs::write(
            staged.join(BUILD_METADATA_FILE),
            serde_json::to_string_pretty(&metadata)
                .map_err(|e| format!("Failed to serialize build metadata: {e}"))?,
        )
        .map_err(|e| format!("Failed to write build metadata: {e}"))?;

        if is_isolated_copy_running(&executable_path_for(args.output_dir)) {
            return Err("Please close Antigravity CPA before rebuilding its copy.".to_string());
        }
        if args.output_dir.exists() {
            fs::remove_dir_all(args.output_dir).map_err(|e| {
                format!(
                    "Failed to replace existing isolated copy '{}' (make sure Antigravity CPA is closed): {e}",
                    args.output_dir.display()
                )
            })?;
        }
        fs::rename(&staged, args.output_dir)
            .map_err(|e| format!("Failed to commit built isolated copy: {e}"))?;
        Ok(metadata)
    })();

    let _ = fs::remove_dir_all(&staging_root);
    result
}

/// Copies a directory tree without following symlinks, preserving file permissions and Unix symlinks.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn copy_tree(source: &Path, destination: &Path) -> Result<(), String> {
    fs::create_dir_all(destination).map_err(|e| {
        format!(
            "Failed to create directory '{}': {e}",
            destination.display()
        )
    })?;
    for entry in fs::read_dir(source)
        .map_err(|e| format!("Failed to read directory '{}': {e}", source.display()))?
    {
        let entry = entry.map_err(|e| format!("Failed to read directory entry: {e}"))?;
        let target = destination.join(entry.file_name());
        let file_type = entry
            .file_type()
            .map_err(|e| format!("Failed to inspect '{}': {e}", entry.path().display()))?;
        if file_type.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else if file_type.is_file() {
            fs::copy(entry.path(), &target)
                .map_err(|e| format!("Failed to copy '{}': {e}", entry.path().display()))?;
        } else {
            #[cfg(unix)]
            if file_type.is_symlink() {
                let link_target = fs::read_link(entry.path()).map_err(|e| {
                    format!("Failed to read symlink '{}': {e}", entry.path().display())
                })?;
                symlink(&link_target, &target).map_err(|e| {
                    format!("Failed to create symlink '{}': {e}", target.display())
                })?;
            }
        }
    }
    Ok(())
}

/// Rewrites the stock Electron `Info.plist` so the copy is a distinct packaged app that
/// owns the `ecpa-agy` URL scheme used by the sign-in return flow.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn rewrite_macos_info_plist(plist_path: &Path, app_asar_header_sha256: &str) -> Result<(), String> {
    let file = File::open(plist_path)
        .map_err(|e| format!("Failed to open '{}': {e}", plist_path.display()))?;
    let mut info: plist::Value = plist::from_reader_xml(file)
        .map_err(|e| format!("Failed to parse '{}': {e}", plist_path.display()))?;
    let dictionary = info
        .as_dictionary_mut()
        .ok_or_else(|| "Electron Info.plist is not a dictionary".to_string())?;
    if dictionary
        .get("CFBundleVersion")
        .and_then(plist::Value::as_string)
        != Some(EXPECTED_ELECTRON_VERSION)
    {
        return Err(format!(
            "Expected Electron {EXPECTED_ELECTRON_VERSION} in the bundle Info.plist"
        ));
    }
    dictionary.insert(
        "CFBundleExecutable".to_string(),
        plist::Value::from(DISPLAY_NAME),
    );
    dictionary.insert(
        "CFBundleDisplayName".to_string(),
        plist::Value::from(DISPLAY_NAME),
    );
    dictionary.insert("CFBundleName".to_string(), plist::Value::from(DISPLAY_NAME));
    dictionary.insert(
        "CFBundleIdentifier".to_string(),
        plist::Value::from(MACOS_BUNDLE_IDENTIFIER),
    );
    let mut integrity = plist::Dictionary::new();
    integrity.insert("algorithm".to_string(), plist::Value::from("SHA256"));
    integrity.insert(
        "hash".to_string(),
        plist::Value::from(app_asar_header_sha256),
    );
    let mut integrity_by_archive = plist::Dictionary::new();
    integrity_by_archive.insert(
        "Resources/app.asar".to_string(),
        plist::Value::Dictionary(integrity),
    );
    dictionary.insert(
        "ElectronAsarIntegrity".to_string(),
        plist::Value::Dictionary(integrity_by_archive),
    );
    let mut url_type = plist::Dictionary::new();
    url_type.insert("CFBundleTypeRole".to_string(), plist::Value::from("Editor"));
    url_type.insert(
        "CFBundleURLName".to_string(),
        plist::Value::from(DISPLAY_NAME),
    );
    url_type.insert(
        "CFBundleURLSchemes".to_string(),
        plist::Value::Array(vec![plist::Value::from(MACOS_URL_SCHEME)]),
    );
    dictionary.insert(
        "CFBundleURLTypes".to_string(),
        plist::Value::Array(vec![plist::Value::Dictionary(url_type)]),
    );
    info.to_file_xml(plist_path)
        .map_err(|e| format!("Failed to write '{}': {e}", plist_path.display()))
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn run_codesign(arguments: &[&OsStr]) -> Result<(), String> {
    let output = Command::new("codesign")
        .args(arguments)
        .output()
        .map_err(|_| {
            "Signing the Antigravity CPA copy requires the macOS `codesign` tool.".to_string()
        })?;
    if output.status.success() {
        return Ok(());
    }
    let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if detail.is_empty() {
        return Err(format!("codesign failed ({})", output.status));
    }
    Err(format!("codesign failed ({}): {detail}", output.status))
}

/// Ad-hoc code signs the bundle and the patched `language_server`.
///
/// Both are modified after their original signatures were produced, and Apple Silicon
/// refuses to run a Mach-O whose signature does not match its bytes.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn sign_macos_copy(bundle: &Path, language_server: &Path) -> Result<(), String> {
    run_codesign(&[
        "--force".as_ref(),
        "--sign".as_ref(),
        "-".as_ref(),
        language_server.as_os_str(),
    ])?;
    run_codesign(&[
        "--force".as_ref(),
        "--deep".as_ref(),
        "--sign".as_ref(),
        "-".as_ref(),
        bundle.as_os_str(),
    ])?;
    run_codesign(&[
        "--verify".as_ref(),
        "--deep".as_ref(),
        "--strict".as_ref(),
        bundle.as_os_str(),
    ])
}

/// Builds an isolated macOS Apple Silicon Antigravity CPA copy into `output_dir` atomically.
///
/// Strictly read-only on `source_dir`; all work happens in a sibling temporary directory.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn build_isolated_macos_copy(
    args: &BuildIsolatedCopyArgs<'_>,
) -> Result<BuildMetadata, String> {
    if !args.source_dir.is_dir() {
        return Err(format!(
            "Antigravity source directory does not exist: {}",
            args.source_dir.display()
        ));
    }
    let original_resources = args.source_dir.join("Contents").join("Resources");
    let original_asar = original_resources.join("app.asar");
    let original_server = original_resources.join("bin").join("language_server");
    if !original_asar.is_file() || !original_server.is_file() {
        return Err(
            "Source directory is missing Contents/Resources/app.asar or Contents/Resources/bin/language_server"
                .to_string(),
        );
    }

    if is_isolated_copy_running(&executable_path_for(args.output_dir)) {
        return Err("Please close Antigravity CPA before rebuilding its copy.".to_string());
    }
    verify_electron_archive(args.electron_archive, args.electron_checksums)?;

    let verified_version = read_package_version_from_asar(&original_asar)?
        .ok_or_else(|| "app.asar package.json is missing version".to_string())?;
    if !args.skip_binary_patch
        && !binary_patch::SUPPORTED_VERSIONS.contains(&verified_version.as_str())
    {
        return Err(format!(
            "Unsupported macOS ARM64 language server version: {verified_version}"
        ));
    }

    let parent = args
        .output_dir
        .parent()
        .ok_or_else(|| "Invalid output directory".to_string())?;
    fs::create_dir_all(parent)
        .map_err(|e| format!("Failed to create output parent directory: {e}"))?;

    let staging_root = parent.join(format!(
        ".ecpa-antigravity-build-{}",
        uuid::Uuid::new_v4().simple()
    ));
    fs::create_dir_all(&staging_root)
        .map_err(|e| format!("Failed to create build staging directory: {e}"))?;

    let result = (|| -> Result<BuildMetadata, String> {
        let staged = staging_root.join("staged");
        extract_zip_safely(args.electron_archive, &staged)?;
        let unpacked_app = staged.join("Electron.app");
        let macos_directory = unpacked_app.join("Contents").join("MacOS");
        if !macos_directory.join(STOCK_ELECTRON_EXECUTABLE).is_file() {
            return Err(format!(
                "Electron archive does not contain Electron.app/Contents/MacOS/{STOCK_ELECTRON_EXECUTABLE}"
            ));
        }
        let bundle = staged.join(format!("{DISPLAY_NAME}.app"));
        fs::rename(&unpacked_app, &bundle)
            .map_err(|e| format!("Failed to name the Electron bundle: {e}"))?;
        let macos_directory = bundle.join("Contents").join("MacOS");
        fs::rename(
            macos_directory.join(STOCK_ELECTRON_EXECUTABLE),
            macos_directory.join(DISPLAY_NAME),
        )
        .map_err(|e| format!("Failed to name the bundle executable: {e}"))?;
        let resources = bundle.join("Contents").join("Resources");

        let app_root = staging_root.join("app");
        asar::extract_asar(&original_asar, &app_root)?;

        let pkg_raw = fs::read_to_string(app_root.join("package.json"))
            .map_err(|e| format!("Failed to read extracted package.json: {e}"))?;
        let pkg: serde_json::Value = serde_json::from_str(&pkg_raw)
            .map_err(|e| format!("Failed to parse extracted package.json: {e}"))?;
        let pkg_version = pkg
            .get("version")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        if pkg_version != verified_version {
            return Err(format!(
                "app.asar package version {pkg_version:?} does not match verified source {verified_version:?}"
            ));
        }

        let default_app = resources.join("default_app.asar");
        if default_app.exists() {
            let _ = fs::remove_file(&default_app);
        }
        js_patch::install_bridge_runtime(
            &app_root,
            args.bridge_config_path,
            args.diagnostics_dir,
            args.profile_dir,
        )?;

        let app_asar = resources.join("app.asar");
        asar::pack_asar(
            &app_root,
            &app_asar,
            Some("node_modules/chrome-devtools-mcp"),
        )?;

        let staged_bin = resources.join("bin");
        copy_tree(&original_resources.join("bin"), &staged_bin)?;
        let staged_server = staged_bin.join("language_server");

        let patch_report = if args.skip_binary_patch {
            binary_patch::BinaryPatchReport {
                login_isolated: false,
                context_cap_lifted: false,
                renderer_patched: false,
                pe_signature_stripped: false,
            }
        } else {
            binary_patch::patch_macos_arm64_language_server(&staged_server, &verified_version)?
        };

        rewrite_macos_info_plist(
            &bundle.join("Contents").join("Info.plist"),
            &asar::header_sha256(&app_asar)?,
        )?;

        let metadata = BuildMetadata {
            version: verified_version.clone(),
            source_path: args.source_dir.to_string_lossy().into_owned(),
            built_at: chrono::Utc::now().to_rfc3339(),
            executable_path: executable_path_for(args.output_dir)
                .to_string_lossy()
                .into_owned(),
            bridge_config_path: args.bridge_config_path.to_string_lossy().into_owned(),
            login_isolated: patch_report.login_isolated,
            context_cap_lifted: patch_report.context_cap_lifted,
            renderer_patched: patch_report.renderer_patched,
        };
        fs::write(
            resources.join(BUILD_METADATA_FILE),
            serde_json::to_string_pretty(&metadata)
                .map_err(|e| format!("Failed to serialize build metadata: {e}"))?,
        )
        .map_err(|e| format!("Failed to write build metadata: {e}"))?;

        if !args.skip_codesign {
            sign_macos_copy(&bundle, &staged_server)?;
        }

        if is_isolated_copy_running(&executable_path_for(args.output_dir)) {
            return Err("Please close Antigravity CPA before rebuilding its copy.".to_string());
        }
        if args.output_dir.exists() {
            fs::remove_dir_all(args.output_dir).map_err(|e| {
                format!(
                    "Failed to replace existing isolated copy '{}' (make sure Antigravity CPA is closed): {e}",
                    args.output_dir.display()
                )
            })?;
        }
        fs::rename(&bundle, args.output_dir)
            .map_err(|e| format!("Failed to commit built isolated copy: {e}"))?;
        Ok(metadata)
    })();

    let _ = fs::remove_dir_all(&staging_root);
    result
}

/// Locates the build metadata marker of a built copy.
///
/// The macOS copy is an app bundle, and a file in the bundle root would break its code
/// signature, so bundles keep the marker inside the sealed `Resources` directory.
fn build_metadata_path(output_dir: &Path) -> PathBuf {
    let root_marker = output_dir.join(BUILD_METADATA_FILE);
    if root_marker.is_file() {
        return root_marker;
    }
    #[cfg(target_os = "macos")]
    {
        output_dir
            .join("Contents")
            .join("Resources")
            .join(BUILD_METADATA_FILE)
    }
    #[cfg(not(target_os = "macos"))]
    {
        root_marker
    }
}

/// Checks whether the isolated Antigravity CPA copy executable is currently running.
/// Strictly matches ONLY the isolated copy's exact executable path — NEVER original Antigravity.
pub(crate) fn is_isolated_copy_running(executable: &Path) -> bool {
    if !executable.is_file() {
        return false;
    }
    let Ok(canonical_target) = fs::canonicalize(executable) else {
        return false;
    };
    let mut sys = sysinfo::System::new();
    sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    sys.processes().values().any(|proc| {
        proc.exe()
            .and_then(|p| fs::canonicalize(p).ok())
            .is_some_and(|p| p == canonical_target)
    })
}

pub(crate) fn inspect_built_copy(output_dir: &Path) -> BuiltCopyStatus {
    let exe = executable_path_for(output_dir);
    let metadata_path = build_metadata_path(output_dir);
    let metadata = fs::read_to_string(&metadata_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<BuildMetadata>(&raw).ok());
    let built = exe.is_file() && metadata.is_some();
    let running = if built {
        is_isolated_copy_running(&exe)
    } else {
        false
    };
    BuiltCopyStatus {
        output_dir: output_dir.to_string_lossy().into_owned(),
        built,
        executable_path: exe.to_string_lossy().into_owned(),
        running,
        metadata,
    }
}

pub(crate) fn launch_isolated_copy(output_dir: &Path) -> Result<(), String> {
    let status = inspect_built_copy(output_dir);
    if !status.built {
        return Err("Isolated Antigravity CPA copy is not built yet.".to_string());
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(output_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Failed to launch Antigravity CPA: {e}"))?;
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let exe = PathBuf::from(&status.executable_path);
        let mut cmd = Command::new(&exe);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        cmd.spawn()
            .map_err(|e| format!("Failed to launch '{}': {e}", exe.display()))?;
        Ok(())
    }
}

pub(crate) fn remove_isolated_copy(output_dir: &Path) -> Result<(), String> {
    if !output_dir.exists() {
        return Ok(());
    }
    // Safety guard: only delete directories carrying our own BUILD_METADATA_FILE marker!
    if !build_metadata_path(output_dir).is_file() {
        return Err(
            "Refusing to remove directory: missing Antigravity CPA build metadata marker."
                .to_string(),
        );
    }
    let exe = executable_path_for(output_dir);
    if is_isolated_copy_running(&exe) {
        return Err("Please close Antigravity CPA before removing its copy.".to_string());
    }
    fs::remove_dir_all(output_dir)
        .map_err(|e| format!("Failed to remove isolated copy: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::write::SimpleFileOptions;

    #[test]
    fn isolated_windows_copy_builds_end_to_end_with_synthetic_fixtures() {
        let root = ecpa_core::unique_test_temp_path("cpa-agy-builder-e2e");
        let source = root.join("mock-source");
        let cache = root.join("cache");
        let output = root.join("dist/Antigravity CPA");
        let bridge_cfg = root.join("bridge-config.json");
        let diag_dir = root.join("diagnostics");
        let profile_dir = root.join("profile");

        // 1. Build synthetic Antigravity source tree (NEVER touching real local Antigravity!)
        let app_src = root.join("app-src");
        js_patch::tests::write_synthetic_app_tree(&app_src, "2.36.0");
        fs::create_dir_all(source.join("resources/bin")).unwrap();
        asar::pack_asar(&app_src, &source.join("resources/app.asar"), None).unwrap();
        fs::write(source.join("resources/bin/language_server.exe"), b"MOCK_LS").unwrap();

        // 2. Build synthetic Electron 44.9.1 zip + SHASUMS256.txt
        fs::create_dir_all(&cache).unwrap();
        let archive_path = cache.join("electron-v44.9.1-win32-x64.zip");
        {
            let file = File::create(&archive_path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let opts = SimpleFileOptions::default();
            zip.start_file("version", opts).unwrap();
            zip.write_all(b"v44.9.1\n").unwrap();
            zip.start_file("electron.exe", opts).unwrap();
            zip.write_all(b"MOCK_ELECTRON").unwrap();
            zip.finish().unwrap();
        }
        let archive_hash = sha256_file(&archive_path).unwrap();
        let checksums_path = cache.join(ELECTRON_CHECKSUMS_FILE);
        fs::write(
            &checksums_path,
            format!("{archive_hash} *electron-v44.9.1-win32-x64.zip\n"),
        )
        .unwrap();

        // 3. Build isolated copy
        let meta = build_isolated_windows_copy(&BuildIsolatedCopyArgs {
            source_dir: &source,
            electron_archive: &archive_path,
            electron_checksums: &checksums_path,
            output_dir: &output,
            bridge_config_path: &bridge_cfg,
            diagnostics_dir: &diag_dir,
            profile_dir: &profile_dir,
            skip_strict_source_hashes: true,
            skip_binary_patch: true,
            skip_codesign: false,
        })
        .unwrap();

        assert_eq!(meta.version, "2.36.0");
        assert!(output.join("Antigravity CPA.exe").is_file());
        assert!(output.join("resources/app.asar").is_file());
        assert!(output.join(BUILD_METADATA_FILE).is_file());

        // Verify embedded bridge runtime and bridge-target.json are packed into output app.asar
        let bridge_target = asar::read_asar_file(
            &output.join("resources/app.asar"),
            "dist/ecpa-bridge/bridge-target.json",
        )
        .unwrap();
        let target_json: serde_json::Value = serde_json::from_slice(&bridge_target).unwrap();
        assert_eq!(
            target_json["bridgeConfigPath"].as_str().unwrap(),
            bridge_cfg.to_string_lossy()
        );
        assert_eq!(
            target_json["profileDir"].as_str().unwrap(),
            profile_dir.to_string_lossy()
        );

        // Verify source was NOT modified
        assert_eq!(
            fs::read(source.join("resources/bin/language_server.exe")).unwrap(),
            b"MOCK_LS"
        );

        // Verify safe removal works with marker, and refuses directories without marker
        let unsafe_dir = root.join("other-dir");
        fs::create_dir_all(&unsafe_dir).unwrap();
        assert!(remove_isolated_copy(&unsafe_dir).is_err());
        remove_isolated_copy(&output).unwrap();
        assert!(!output.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn zip_extraction_restores_symlinks_and_rejects_escaping_targets() {
        let root = ecpa_core::unique_test_temp_path("cpa-agy-zip-symlinks");
        fs::create_dir_all(&root).unwrap();
        let write_archive = |path: &Path, link_target: &str| {
            let file = File::create(path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let opts = SimpleFileOptions::default();
            zip.start_file("Electron.app/Contents/MacOS/Electron", opts)
                .unwrap();
            zip.write_all(b"MOCK_ELECTRON").unwrap();
            zip.add_symlink(
                "Electron.app/Contents/Frameworks/Dummy.framework/Versions/Current",
                link_target,
                opts,
            )
            .unwrap();
            zip.finish().unwrap();
        };

        let safe = root.join("safe.zip");
        write_archive(&safe, "A");
        extract_zip_safely(&safe, &root.join("safe")).unwrap();
        let link =
            root.join("safe/Electron.app/Contents/Frameworks/Dummy.framework/Versions/Current");
        assert!(fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(fs::read_link(&link).unwrap(), Path::new("A"));

        let escaping = root.join("escaping.zip");
        write_archive(&escaping, "../../../../../../../../escape");
        assert!(extract_zip_safely(&escaping, &root.join("escaping")).is_err());

        // Each link target stays inside lexically, but the second one resolves through the
        // first one to an existing directory outside the extract root.
        let chained = root.join("chained.zip");
        fs::create_dir_all(root.join("sibling/outside")).unwrap();
        {
            let file = File::create(&chained).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let opts = SimpleFileOptions::default();
            zip.add_symlink("Electron.app/Contents/dir/up", "../..", opts)
                .unwrap();
            zip.add_symlink(
                "Electron.app/Contents/dir/through",
                "up/../../sibling/outside",
                opts,
            )
            .unwrap();
            zip.start_file("Electron.app/Contents/dir/through/escaped.txt", opts)
                .unwrap();
            zip.write_all(b"MOCK").unwrap();
            zip.finish().unwrap();
        }
        assert!(extract_zip_safely(&chained, &root.join("chained")).is_err());
        assert!(!root.join("sibling/outside/escaped.txt").exists());

        let _ = fs::remove_dir_all(&root);
    }

    fn stock_electron_plist(electron_version: &str) -> Vec<u8> {
        let mut stock = plist::Dictionary::new();
        stock.insert(
            "CFBundleVersion".to_string(),
            plist::Value::from(electron_version),
        );
        stock.insert(
            "CFBundleExecutable".to_string(),
            plist::Value::from(STOCK_ELECTRON_EXECUTABLE),
        );
        stock.insert(
            "CFBundleIdentifier".to_string(),
            plist::Value::from("com.github.Electron"),
        );
        stock.insert(
            "CFBundleDisplayName".to_string(),
            plist::Value::from("Electron"),
        );
        stock.insert(
            "CFBundleIconFile".to_string(),
            plist::Value::from("electron.icns"),
        );
        let mut xml = Vec::new();
        plist::Value::Dictionary(stock)
            .to_writer_xml(&mut xml)
            .unwrap();
        xml
    }

    #[test]
    fn macos_info_plist_rewrite_rebrands_bundle_and_tracks_app_asar_integrity() {
        let root = ecpa_core::unique_test_temp_path("cpa-agy-macos-plist");
        fs::create_dir_all(&root).unwrap();
        let plist_path = root.join("Info.plist");
        fs::write(&plist_path, stock_electron_plist(EXPECTED_ELECTRON_VERSION)).unwrap();

        rewrite_macos_info_plist(&plist_path, "abc123").unwrap();

        let info: plist::Value = plist::from_reader_xml(File::open(&plist_path).unwrap()).unwrap();
        let dictionary = info.as_dictionary().unwrap();
        let string = |key: &str| dictionary.get(key).and_then(plist::Value::as_string);
        assert_eq!(string("CFBundleIdentifier"), Some(MACOS_BUNDLE_IDENTIFIER));
        assert_eq!(string("CFBundleExecutable"), Some(DISPLAY_NAME));
        assert_eq!(string("CFBundleName"), Some(DISPLAY_NAME));
        assert_eq!(string("CFBundleDisplayName"), Some(DISPLAY_NAME));
        assert_eq!(string("CFBundleIconFile"), Some("electron.icns"));
        let integrity = dictionary
            .get("ElectronAsarIntegrity")
            .and_then(plist::Value::as_dictionary)
            .and_then(|archives| archives.get("Resources/app.asar"))
            .and_then(plist::Value::as_dictionary)
            .unwrap();
        assert_eq!(
            integrity.get("hash").and_then(plist::Value::as_string),
            Some("abc123")
        );
        let schemes = dictionary
            .get("CFBundleURLTypes")
            .and_then(plist::Value::as_array)
            .and_then(|types| types.first())
            .and_then(plist::Value::as_dictionary)
            .and_then(|url_type| url_type.get("CFBundleURLSchemes"))
            .and_then(plist::Value::as_array)
            .unwrap();
        assert_eq!(schemes[0].as_string(), Some(MACOS_URL_SCHEME));

        fs::write(&plist_path, stock_electron_plist("44.9.0")).unwrap();
        assert!(rewrite_macos_info_plist(&plist_path, "abc123").is_err());

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn isolated_macos_copy_builds_end_to_end_with_synthetic_fixtures() {
        let root = ecpa_core::unique_test_temp_path("cpa-agy-builder-macos-e2e");
        fs::create_dir_all(&root).unwrap();
        let source = root.join("mock-source/Antigravity.app");
        let cache = root.join("cache");
        let output = root.join("dist/Antigravity CPA.app");
        let bridge_cfg = root.join("bridge-config.json");
        let diag_dir = root.join("diagnostics");
        let profile_dir = root.join("profile");

        let app_src = root.join("app-src");
        js_patch::tests::write_synthetic_app_tree(&app_src, "2.36.0");
        let source_resources = source.join("Contents/Resources");
        fs::create_dir_all(source_resources.join("bin")).unwrap();
        asar::pack_asar(&app_src, &source_resources.join("app.asar"), None).unwrap();
        fs::write(source_resources.join("bin/language_server"), b"MOCK_LS").unwrap();

        fs::create_dir_all(&cache).unwrap();
        let archive_path = cache.join(ELECTRON_ARCHIVE_NAME);
        {
            let file = File::create(&archive_path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let opts = SimpleFileOptions::default();
            zip.start_file("Electron.app/Contents/Info.plist", opts)
                .unwrap();
            zip.write_all(&stock_electron_plist(EXPECTED_ELECTRON_VERSION))
                .unwrap();
            zip.start_file("Electron.app/Contents/MacOS/Electron", opts)
                .unwrap();
            zip.write_all(b"MOCK_ELECTRON").unwrap();
            zip.start_file("Electron.app/Contents/Resources/default_app.asar", opts)
                .unwrap();
            zip.write_all(b"MOCK_DEFAULT_APP").unwrap();
            zip.add_symlink(
                "Electron.app/Contents/Frameworks/Dummy.framework/Versions/Current",
                "A",
                opts,
            )
            .unwrap();
            zip.finish().unwrap();
        }
        let archive_hash = sha256_file(&archive_path).unwrap();
        let checksums_path = cache.join(ELECTRON_CHECKSUMS_FILE);
        fs::write(
            &checksums_path,
            format!("{archive_hash} *{ELECTRON_ARCHIVE_NAME}\n"),
        )
        .unwrap();

        let metadata = build_isolated_macos_copy(&BuildIsolatedCopyArgs {
            source_dir: &source,
            electron_archive: &archive_path,
            electron_checksums: &checksums_path,
            output_dir: &output,
            bridge_config_path: &bridge_cfg,
            diagnostics_dir: &diag_dir,
            profile_dir: &profile_dir,
            skip_strict_source_hashes: false,
            skip_binary_patch: true,
            skip_codesign: true,
        })
        .unwrap();

        assert_eq!(metadata.version, "2.36.0");
        let contents = output.join("Contents");
        assert_eq!(
            fs::read(contents.join("MacOS").join(DISPLAY_NAME)).unwrap(),
            b"MOCK_ELECTRON"
        );
        assert!(!contents
            .join("MacOS")
            .join(STOCK_ELECTRON_EXECUTABLE)
            .exists());
        assert!(!contents.join("Resources/default_app.asar").exists());
        assert_eq!(
            fs::read(contents.join("Resources/bin/language_server")).unwrap(),
            b"MOCK_LS"
        );
        assert!(
            fs::symlink_metadata(contents.join("Frameworks/Dummy.framework/Versions/Current"))
                .unwrap()
                .file_type()
                .is_symlink()
        );

        let app_asar = contents.join("Resources/app.asar");
        let bridge_target =
            asar::read_asar_file(&app_asar, "dist/ecpa-bridge/bridge-target.json").unwrap();
        let target_json: serde_json::Value = serde_json::from_slice(&bridge_target).unwrap();
        assert_eq!(
            target_json["profileDir"].as_str().unwrap(),
            profile_dir.to_string_lossy()
        );
        let info: plist::Value =
            plist::from_reader_xml(File::open(contents.join("Info.plist")).unwrap()).unwrap();
        assert_eq!(
            info.as_dictionary()
                .unwrap()
                .get("ElectronAsarIntegrity")
                .and_then(plist::Value::as_dictionary)
                .and_then(|archives| archives.get("Resources/app.asar"))
                .and_then(plist::Value::as_dictionary)
                .and_then(|integrity| integrity.get("hash"))
                .and_then(plist::Value::as_string),
            Some(asar::header_sha256(&app_asar).unwrap().as_str())
        );

        let status = inspect_built_copy(&output);
        assert!(status.built);
        assert!(!output.join(BUILD_METADATA_FILE).exists());
        assert_eq!(
            status.executable_path,
            contents.join("MacOS").join(DISPLAY_NAME).to_string_lossy()
        );
        assert_eq!(
            fs::read(source_resources.join("bin/language_server")).unwrap(),
            b"MOCK_LS"
        );

        remove_isolated_copy(&output).unwrap();
        assert!(!output.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn real_macos_copy_build_from_environment() {
        let read = |name: &str| std::env::var_os(name).map(PathBuf::from);
        let (
            Some(source_dir),
            Some(electron_archive),
            Some(electron_checksums),
            Some(output_dir),
            Some(bridge_config_path),
            Some(diagnostics_dir),
            Some(profile_dir),
        ) = (
            read("ECPA_AGY_BUILD_SOURCE_DIR"),
            read("ECPA_AGY_BUILD_ELECTRON_ARCHIVE"),
            read("ECPA_AGY_BUILD_ELECTRON_CHECKSUMS"),
            read("ECPA_AGY_BUILD_OUTPUT_DIR"),
            read("ECPA_AGY_BUILD_BRIDGE_CONFIG"),
            read("ECPA_AGY_BUILD_DIAGNOSTICS_DIR"),
            read("ECPA_AGY_BUILD_PROFILE_DIR"),
        )
        else {
            eprintln!("skipped: set the ECPA_AGY_BUILD_* variables to build from a real source");
            return;
        };

        let metadata = build_isolated_macos_copy(&BuildIsolatedCopyArgs {
            source_dir: &source_dir,
            electron_archive: &electron_archive,
            electron_checksums: &electron_checksums,
            output_dir: &output_dir,
            bridge_config_path: &bridge_config_path,
            diagnostics_dir: &diagnostics_dir,
            profile_dir: &profile_dir,
            skip_strict_source_hashes: false,
            skip_binary_patch: false,
            skip_codesign: false,
        })
        .unwrap();
        eprintln!("{metadata:?}");
        assert!(inspect_built_copy(&output_dir).built);
        run_codesign(&[
            "--verify".as_ref(),
            "--deep".as_ref(),
            "--strict".as_ref(),
            output_dir.as_os_str(),
        ])
        .unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn copy_tree_preserves_files_and_symlinks() {
        let root = ecpa_core::unique_test_temp_path("cpa-agy-copy-tree");
        let src = root.join("src");
        let dst = root.join("dst");
        fs::create_dir_all(src.join("nested")).unwrap();
        fs::write(src.join("nested/file.bin"), b"DATA").unwrap();
        symlink("nested/file.bin", src.join("link.bin")).unwrap();

        copy_tree(&src, &dst).unwrap();

        assert_eq!(fs::read(dst.join("nested/file.bin")).unwrap(), b"DATA");
        let link = dst.join("link.bin");
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(fs::read_link(&link).unwrap(), Path::new("nested/file.bin"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn macos_builder_rejects_unsupported_version_before_extracting_electron() {
        let root = ecpa_core::unique_test_temp_path("cpa-agy-macos-unsupported-ver");
        let source = root.join("Antigravity.app");
        let cache = root.join("cache");
        let output = root.join("dist/Antigravity CPA.app");
        let app_src = root.join("app-src");
        js_patch::tests::write_synthetic_app_tree(&app_src, "9.99.0");
        let source_resources = source.join("Contents/Resources");
        fs::create_dir_all(source_resources.join("bin")).unwrap();
        asar::pack_asar(&app_src, &source_resources.join("app.asar"), None).unwrap();
        fs::write(source_resources.join("bin/language_server"), b"MOCK_LS").unwrap();

        fs::create_dir_all(&cache).unwrap();
        let archive_path = cache.join(ELECTRON_ARCHIVE_NAME);
        fs::write(&archive_path, b"NOT_A_ZIP").unwrap();
        let archive_hash = sha256_file(&archive_path).unwrap();
        let checksums_path = cache.join(ELECTRON_CHECKSUMS_FILE);
        fs::write(
            &checksums_path,
            format!("{archive_hash} *{ELECTRON_ARCHIVE_NAME}\n"),
        )
        .unwrap();

        let err = build_isolated_macos_copy(&BuildIsolatedCopyArgs {
            source_dir: &source,
            electron_archive: &archive_path,
            electron_checksums: &checksums_path,
            output_dir: &output,
            bridge_config_path: &root.join("bridge-config.json"),
            diagnostics_dir: &root.join("diagnostics"),
            profile_dir: &root.join("profile"),
            skip_strict_source_hashes: false,
            skip_binary_patch: false,
            skip_codesign: true,
        })
        .unwrap_err();
        assert!(err.contains("Unsupported macOS ARM64 language server version: 9.99.0"));

        let _ = fs::remove_dir_all(&root);
    }
}
