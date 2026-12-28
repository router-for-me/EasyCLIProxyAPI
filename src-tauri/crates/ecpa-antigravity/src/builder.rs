//! Isolated Antigravity CPA copy detector, Electron runtime manager, and builder.
//!
//! Strictly NEVER modifies the original Antigravity installation or its user profile.

use super::{asar, binary_patch::{self, detect_macos_arch, MacArch}, js_patch};
use crate::StrErr;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Write};
#[cfg(unix)]
use std::io::Read;
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{LazyLock, Mutex};
use std::time::SystemTime;
use zip::ZipArchive;

pub(crate) const EXPECTED_ELECTRON_VERSION: &str = "44.9.1";
pub(crate) const DISPLAY_NAME: &str = "Antigravity CPA";
pub(crate) const BUILD_METADATA_FILE: &str = ".ecpa-antigravity-build.json";
const MACOS_BUNDLE_IDENTIFIER: &str = "com.ecpa.antigravity";
const MACOS_URL_SCHEME: &str = "ecpa-agy";
const STOCK_ELECTRON_EXECUTABLE: &str = "Electron";

pub(crate) fn running_under_rosetta() -> bool {
    #[cfg(target_os = "macos")]
    {
        static TRANSLATED: LazyLock<bool> = LazyLock::new(|| {
            let mut translated: libc::c_int = 0;
            let mut size = std::mem::size_of_val(&translated);
            // SAFETY: The output buffer is a writable integer of the supplied size.
            let result = unsafe {
                libc::sysctlbyname(
                    c"sysctl.proc_translated".as_ptr(), (&mut translated as *mut libc::c_int).cast(),
                    &mut size, std::ptr::null_mut(), 0,
                )
            };
            result == 0 && translated == 1
        });
        *TRANSLATED
    }
    #[cfg(not(target_os = "macos"))]
    false
}

fn native_mac_arch() -> MacArch {
    if cfg!(target_arch = "aarch64") || running_under_rosetta() { MacArch::Arm64 } else { MacArch::X64 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BuildTarget { Mac(MacArch), Windows, Linux }

impl BuildTarget {
    pub(crate) fn for_source(source: &Path) -> Result<Self, String> {
        if cfg!(target_os = "macos") {
            let server = source.join("Contents/Resources/bin/language_server");
            // Allow pre-download before an installation is selected.
            if server.is_file() { return detect_macos_arch(&server).map(Self::Mac); }
            Ok(Self::Mac(native_mac_arch()))
        } else if cfg!(target_os = "windows") {
            Ok(Self::Windows)
        } else {
            Ok(Self::Linux)
        }
    }

    pub(crate) fn archive_name(self) -> &'static str {
        match self {
            Self::Mac(MacArch::Arm64) => "electron-v44.9.1-darwin-arm64.zip",
            Self::Mac(MacArch::X64) => "electron-v44.9.1-darwin-x64.zip",
            Self::Windows => "electron-v44.9.1-win32-x64.zip",
            Self::Linux => "electron-v44.9.1-linux-x64.zip",
        }
    }

    pub(crate) fn layouts(self) -> &'static [&'static str] {
        match self {
            Self::Mac(MacArch::Arm64) => binary_patch::SUPPORTED_MACOS_ARM64_VERSIONS,
            Self::Mac(MacArch::X64) => binary_patch::SUPPORTED_MACOS_X64_VERSIONS,
            Self::Windows | Self::Linux => binary_patch::SUPPORTED_VERSIONS,
        }
    }
}

pub(crate) const ELECTRON_CHECKSUMS_FILE: &str = "electron-44.9.1-SHASUMS256.txt";
const ELECTRON_RELEASE_BASE: &str = "https://github.com/electron/electron/releases/download/v44.9.1";
const WINDOWS_UNPACKED_HASH_235_238: &str = "6e7ec1d5d3ec795c1690199398b7f8f54527939fe96966de786fc54628f88ecb";
const WINDOWS_UNPACKED_HASH_239: &str = "0c0da4f744eac2a9fa844fd0515382d325f276d5186c4e12b243de85f6b9df89";
const WINDOWS_VERIFIED_VERSIONS: &[(&str, &str, &str, &str)] = &[
    ("2.35.1", "9f0aad7274795d7fbde04931d96b348dcfc5f3d81d7373e6b70aeb09307442df", "73ce9a2405b455a93d1f13db2ae555da50406110217a349b6dd85c377fbdb9d1", WINDOWS_UNPACKED_HASH_235_238),
    ("2.35.2", "e057115571cf5085406d20f2427a5afac272b712ec84332c7157da0113d4b2d0", "fcdf7454007c6edc8162e601628c28cc1e6f575be849f329bb864c41ba6e6b02", WINDOWS_UNPACKED_HASH_235_238),
    ("2.36.0", "d2bc25eab00f2ff6f14395e45f13347eef605af5a63f28db7edbfd2ab42a7571", "a8895eeba5c358b02ef369ce239e334aa4627b2a4e95763497b5242e098ebdee", WINDOWS_UNPACKED_HASH_235_238),
    ("2.37.0", "7781b2aa00300902a2a3e2e5f6722eedc32216c290f426b47b767c7ce8c08e5f", "777e6d1cce5c93a9802d6dd47d708e330bbe1526cbc0b6a57db2b3cc0bf3023c", WINDOWS_UNPACKED_HASH_235_238),
    ("2.38.0", "2c503f76478789fdb3eb6d50fbcaa679ce3ad953fe7ac2c08a93d368981ef192", "4faa9277c25164c81036012c6aa1c8ebfa49e1aa482f51a0ba64cd5ef0bf9fd4", WINDOWS_UNPACKED_HASH_235_238),
    ("2.39.0", "5648860bfb7c4ed5fca02c94a1f5bc3b373efd906c9b91f11eeab5b605610677", "967e455eb334c50c37c213663dd805c78ddbf530f46c47c3ab16931541927f7c", WINDOWS_UNPACKED_HASH_239),
    ("2.43.0", "817d08c3ddaf271b6f024dab73c15f6f2b05b65a6e88f840603c5c2a3b3b850f", "549edf224263ae64d0fda3c66f7d27357f207b6260d9d6e023fc3400e584f3d8", WINDOWS_UNPACKED_HASH_239),
    ("2.43.1", "8f9bc53c9069bb8d97568f45016224e7e7b937028272543bd6f58c816e7703d2", "4983d9bda866057ad119e6635f268eeb1f0a6fa26d7155a703d3ca7b58152674", WINDOWS_UNPACKED_HASH_239),
];
const MACOS_HELPER_VARIANTS: &[(&str, &str)] = &[
    ("", ""),
    (" (GPU)", ".gpu"),
    (" (Plugin)", ".plugin"),
    (" (Renderer)", ".renderer"),
];
const TEAM_BOUND_ENTITLEMENTS: &[&str] = &[
    "application-identifier",
    "com.apple.application-identifier",
    "com.apple.developer.team-identifier",
    "com.apple.security.application-groups",
    "keychain-access-groups",
];

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SourceInspection {
    pub path: String,
    pub exists: bool,
    pub version: Option<String>,
    pub minimum_version: String,
    pub supported_version: bool,
    pub can_build: bool,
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
    pub local_override: bool,
    pub archive_name_mismatch: bool,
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
    pub arch_mismatch: bool,
    pub executable_path: String,
    pub running: bool,
    pub metadata: Option<BuildMetadata>,
}

pub(crate) fn platform_supported() -> bool {
    cfg!(any(
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "macos", any(target_arch = "aarch64", target_arch = "x86_64"))
    ))
}

pub(crate) fn default_source_path() -> PathBuf {
    #[cfg(target_os = "windows")]
    return std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| ecpa_core::runtime::resolve_home_dir().unwrap_or_default().join("AppData/Local"))
        .join("Programs/antigravity");
    #[cfg(target_os = "macos")]
    return PathBuf::from("/Applications/Antigravity.app");
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    PathBuf::from("/opt/antigravity")
}

pub(crate) fn default_output_dir(bridge_root: &Path) -> PathBuf {
    bridge_root.join("dist").join(if cfg!(target_os = "macos") { format!("{DISPLAY_NAME}.app") } else { DISPLAY_NAME.into() })
}

pub(crate) fn executable_path_for(output_dir: &Path) -> PathBuf {
    if cfg!(target_os = "windows") { output_dir.join(format!("{DISPLAY_NAME}.exe")) }
    else if cfg!(target_os = "macos") { output_dir.join("Contents/MacOS").join(DISPLAY_NAME) }
    else { output_dir.join(DISPLAY_NAME) }
}

// ---------- Metadata-Keyed SHA-256 & ASAR Version Cache ----------

#[cfg(unix)]
type FileStamp = (u64, Option<SystemTime>, (i64, i64), u64, u64);
#[cfg(windows)]
type FileStamp = (u64, Option<SystemTime>, Option<SystemTime>);
#[cfg(not(any(unix, windows)))]
type FileStamp = (u64, Option<SystemTime>);

fn file_stamp(path: &Path) -> Result<FileStamp, String> {
    let m = fs::metadata(path).path_ctx("stat", path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        return Ok((m.len(), m.modified().ok(), (m.ctime(), m.ctime_nsec()), m.ino(), m.dev()));
    }
    #[cfg(windows)]
    return Ok((m.len(), m.modified().ok(), m.created().ok()));
    #[cfg(not(any(unix, windows)))]
    Ok((m.len(), m.modified().ok()))
}

struct MetaCache<V>(LazyLock<Mutex<HashMap<PathBuf, (FileStamp, V)>>>);
impl<V: Clone> MetaCache<V> {
    const fn new() -> Self { Self(LazyLock::new(|| Mutex::new(HashMap::new()))) }
    fn get_or_try(&self, path: &Path, compute: impl FnOnce() -> Result<V, String>) -> Result<V, String> {
        let stamp = file_stamp(path)?;
        if let Ok(c) = self.0.lock() {
            if let Some((s, v)) = c.get(path) { if *s == stamp { return Ok(v.clone()); } }
        }
        let val = compute()?;
        self.insert_stamped(path, stamp, val.clone());
        Ok(val)
    }
    fn insert_stamped(&self, path: &Path, stamp: FileStamp, val: V) {
        if let Ok(mut c) = self.0.lock() {
            if c.len() >= 512 { c.clear(); }
            c.insert(path.to_path_buf(), (stamp, val));
        }
    }
    #[cfg(test)]
    fn clear(&self) { if let Ok(mut c) = self.0.lock() { c.clear(); } }
}

static SHA256_CACHE: MetaCache<String> = MetaCache::new();
static ASAR_VERSION_CACHE: MetaCache<Option<String>> = MetaCache::new();

#[cfg(test)]
pub(crate) fn clear_metadata_caches() { SHA256_CACHE.clear(); ASAR_VERSION_CACHE.clear(); }

/// Computes SHA-256 of `path` via `ecpa_core::sha256_file`, cached by file metadata stamp.
pub(crate) fn sha256_file(path: &Path) -> Result<String, String> {
    SHA256_CACHE.get_or_try(path, || ecpa_core::sha256_file(path).path_ctx("hash", path))
}

pub(crate) fn tree_sha256(root: &Path) -> Result<String, String> {
    fn collect(dir: &Path, base: &Path, out: &mut Vec<(Vec<String>, PathBuf)>) -> Result<(), String> {
        for entry in fs::read_dir(dir).path_ctx("read directory", dir)? {
            let p = entry.ctx("Failed to inspect directory entry")?.path();
            if p.is_dir() { collect(&p, base, out)?; }
            else if p.is_file() {
                let key = p.strip_prefix(base).unwrap().components()
                    .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase()).collect();
                out.push((key, p));
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    collect(root, root, &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut hasher = Sha256::new();
    for (_, path) in files {
        let rel = path.strip_prefix(root).unwrap().components()
            .map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
        hasher.update(rel.as_bytes());
        hasher.update([0u8]);
        let hex = sha256_file(&path)?;
        let mut raw = [0u8; 32];
        for i in 0..32 { raw[i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap(); }
        hasher.update(raw);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn read_package_version_from_asar(asar_path: &Path) -> Result<Option<String>, String> {
    ASAR_VERSION_CACHE.get_or_try(asar_path, || {
        let v: serde_json::Value = serde_json::from_slice(&asar::read_asar_file(asar_path, "package.json")?)
            .ctx("Invalid package.json in app.asar")?;
        Ok(v.get("version").and_then(serde_json::Value::as_str).map(str::to_string))
    })
}

// Select a candidate only. The staged server must still pass every layout check before writing.
fn candidate_layout(version: &str, layouts: &'static [&'static str]) -> Result<&'static str, String> {
    let actual = semver::Version::parse(version).map_err(|_| format!("Invalid Antigravity version: {version:?}"))?;
    layouts.iter().rev().copied()
        .find(|v| actual.cmp_precedence(&semver::Version::parse(v).unwrap()).is_ge())
        .ok_or_else(|| format!("Antigravity {version} is below the minimum version {}.", layouts[0]))
}

pub(crate) fn inspect_source(source: &Path) -> (SourceInspection, BuildTarget) {
    let path = source.to_string_lossy().into_owned();
    let resources = source.join(if cfg!(target_os = "macos") { "Contents/Resources" } else { "resources" });
    let app_asar = resources.join("app.asar");
    let ls_bin = resources.join(if cfg!(target_os = "macos") { "bin/language_server" } else { "bin/language_server.exe" });
    let detected = BuildTarget::for_source(source);
    let target = detected.as_ref().copied().unwrap_or_else(|_| BuildTarget::Mac(native_mac_arch()));
    let layouts = target.layouts();
    let mut result = SourceInspection {
        path, exists: app_asar.is_file() && ls_bin.is_file(), version: None, minimum_version: layouts[0].into(),
        supported_version: false, can_build: false, hash_verified: false, message: None,
    };
    let check = || -> Result<(), String> {
        if !result.exists {
            return Err("Antigravity resources/app.asar or language_server not found at this path.".into());
        }
        detected?;
        result.version = read_package_version_from_asar(&app_asar)?;
        let version = result.version.as_deref().ok_or("app.asar package.json is missing version")?;
        candidate_layout(version, layouts)?;
        result.supported_version = true;
        if cfg!(target_os = "windows") {
            result.hash_verified = verify_windows_source(source, version)?;
        }
        result.can_build = true;
        Ok(())
    };
    result.message = check().err();
    (result, target)
}

fn windows_helpers(version: &str) -> &'static [(&'static str, Option<&'static str>)] {
    const HELPER: &str = "agy-desktop-helper.exe";
    const RTC: &str = "agy-desktop-rtc.exe";
    match version {
        "2.43.0" => &[
            (HELPER, Some("830e349647c91280e3c629270dd2661a3c51e15529b9cf990e364a6f7a5a213d")),
            (RTC, Some("485c6cb25257235e9305fa66def3d935202f64dd381008cafba5c8a6720cc90f")),
        ],
        "2.43.1" => &[
            (HELPER, Some("03a842cb322b1fc4bce86f4a4621644d63c59152b5295457a716d21d0c21bc47")),
            (RTC, Some("a846b5226fbb09066b84f00fdc4c87e31ddfc09184171d0029042fd833862db7")),
        ],
        _ if semver::Version::parse(version).is_ok_and(|v| v >= semver::Version::new(2, 40, 0)) => {
            &[(HELPER, None), (RTC, None)]
        }
        _ => &[],
    }
}

fn verify_windows_helpers(bin: &Path, helpers: &[(&str, Option<&str>)]) -> Result<(), String> {
    for &(name, expected) in helpers {
        let Some(hash) = expected else { continue; };
        let path = bin.join(name);
        if !path.is_file() { return Err(format!("Missing Windows desktop helper: {name}")); }
        if sha256_file(&path)? != hash { return Err(format!("Windows {name} SHA-256 mismatch")); }
    }
    Ok(())
}

// Unknown releases have no pinned digest. Keep the directory checks for every release.
fn verify_windows_source(source: &Path, version: &str) -> Result<bool, String> {
    let resources = source.join("resources");
    let known = WINDOWS_VERIFIED_VERSIONS.iter().find(|v| v.0 == version);
    if let Some(&(_, expected_asar, expected_ls, _)) = known {
        if sha256_file(&resources.join("app.asar"))? != expected_asar {
            return Err("Windows app.asar SHA-256 mismatch".into());
        }
        if sha256_file(&resources.join("bin/language_server.exe"))? != expected_ls {
            return Err("Windows language_server.exe SHA-256 mismatch".into());
        }
    }
    let mut key_bins: Vec<String> = fs::read_dir(resources.join("bin")).ctx("Failed to read resources\\bin")?
        .collect::<Result<Vec<_>, _>>().ctx("Failed to read resources\\bin entry")?
        .into_iter()
        .filter(|e| e.path().is_file() && e.path().extension().and_then(|s| s.to_str())
            .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "exe" | "cmd" | "bat" | "ps1" | "js")))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    if !key_bins.iter().any(|name| name == "language_server.exe") {
        return Err("Missing resources\\bin\\language_server.exe".into());
    }
    let helpers = windows_helpers(version);
    verify_windows_helpers(&resources.join("bin"), helpers)?;
    key_bins.retain(|name| name != "language_server.exe" && !helpers.iter().any(|(helper, _)| name == helper));
    if !key_bins.is_empty() {
        key_bins.sort();
        return Err(format!("resources\\bin contains unexpected executable files: {key_bins:?}"));
    }
    let unpacked = resources.join("app.asar.unpacked");
    if !unpacked.is_dir() { return Err("Missing official directory: resources\\app.asar.unpacked".into()); }
    if let Some(&(_, _, _, expected_unpacked)) = known {
        if tree_sha256(&unpacked)? != expected_unpacked {
            return Err("Windows app.asar.unpacked SHA-256 mismatch".into());
        }
    }
    Ok(known.is_some())
}

fn expected_electron_checksum(content: &str, archive_name: &str) -> Result<String, String> {
    let mut matches = content.lines().filter_map(|line| {
        let mut p = line.split_whitespace();
        let (h, n) = (p.next()?, p.next()?.trim_start_matches('*'));
        (p.next().is_none() && n == archive_name).then(|| h.to_ascii_lowercase())
    });
    match (matches.next(), matches.next()) {
        (Some(expected), None) => Ok(expected),
        _ => Err(format!("Electron checksum manifest has no unique entry for {archive_name}")),
    }
}

pub(crate) fn verify_electron_archive(archive: &Path, checksums: &Path) -> Result<(), String> {
    let name = archive.file_name().and_then(|s| s.to_str()).ok_or_else(|| "Invalid Electron archive filename".to_string())?;
    let expected = expected_electron_checksum(&fs::read_to_string(checksums).path_ctx("read Electron checksums", checksums)?, name)?;
    let actual = sha256_file(archive)?;
    if actual != expected {
        return Err(format!("Electron archive SHA-256 mismatch: expected {expected}, found {actual}"));
    }
    Ok(())
}

pub(crate) fn inspect_electron_cache(cache_dir: &Path, archive_name: &str, archive_override: Option<&Path>) -> ElectronCacheStatus {
    // Only a missing file permits automatic fallback. Keep inaccessible or invalid selections visible.
    let archive_override = archive_override.filter(|path| !matches!(path.try_exists(), Ok(false)));
    let archive_path = archive_override.map(PathBuf::from).unwrap_or_else(|| cache_dir.join(archive_name));
    let checksums_path = archive_path.parent().unwrap_or(cache_dir).join(ELECTRON_CHECKSUMS_FILE);
    let (archive_exists, checksums_exists) = (archive_path.is_file(), checksums_path.is_file());
    let archive_name_mismatch = cfg!(target_os = "macos") && archive_override.is_some()
        && archive_path.file_name() != Some(OsStr::new(archive_name));
    let (verified, error) = if archive_name_mismatch {
        (false, Some(format!("The selected Electron ZIP does not match the source. Select {archive_name} or use the automatic download.")))
    } else if archive_override.is_some() && !archive_exists {
        (false, Some("Cannot read the selected Electron ZIP.".into()))
    } else if archive_override.is_some() && !checksums_exists {
        (false, Some(format!("Missing {ELECTRON_CHECKSUMS_FILE} next to the selected Electron ZIP.")))
    } else if archive_exists && checksums_exists {
        match verify_electron_archive(&archive_path, &checksums_path) { Ok(()) => (true, None), Err(e) => (false, Some(e)) }
    } else { (false, None) };
    ElectronCacheStatus {
        expected_version: EXPECTED_ELECTRON_VERSION.into(), archive_name: archive_name.into(),
        archive_path: archive_path.to_string_lossy().into_owned(), checksums_path: checksums_path.to_string_lossy().into_owned(),
        archive_exists, local_override: archive_override.is_some(), archive_name_mismatch,
        checksums_exists, verified, size_bytes: fs::metadata(&archive_path).ok().map(|m| m.len()), error,
    }
}

async fn fetch_release_asset(client: &reqwest::Client, url: String, label: &str) -> Result<reqwest::Response, String> {
    let resp = client.get(url).header(reqwest::header::USER_AGENT, ecpa_core::app_user_agent())
        .send().await.ctx(&format!("Failed to download {label}"))?;
    if !resp.status().is_success() {
        return Err(format!("Failed to download {label}: HTTP {}", resp.status().as_u16()));
    }
    Ok(resp)
}

pub(crate) async fn download_electron_runtime(cache_dir: &Path, archive_name: &str, mirror_prefix: Option<&str>) -> Result<ElectronCacheStatus, String> {
    fs::create_dir_all(cache_dir).ctx("Failed to create Electron cache directory")?;
    let mirror = mirror_prefix.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("");
    let client = ecpa_core::shared_http_client("", false, true)?;

    let checksums_bytes = fetch_release_asset(&client, format!("{mirror}{ELECTRON_RELEASE_BASE}/SHASUMS256.txt"), "Electron SHASUMS256.txt")
        .await?.bytes().await.ctx("Failed to read Electron SHASUMS256.txt")?;
    let expected = expected_electron_checksum(&String::from_utf8_lossy(&checksums_bytes), archive_name)?;
    ecpa_core::write_bytes_atomically(&cache_dir.join(ELECTRON_CHECKSUMS_FILE), &checksums_bytes)?;

    let (archive_path, tmp_path) = (cache_dir.join(archive_name), cache_dir.join(format!("{archive_name}.tmp")));
    let resp = fetch_release_asset(&client, format!("{mirror}{ELECTRON_RELEASE_BASE}/{archive_name}"), archive_name).await?;
    let actual = {
        let mut out = BufWriter::with_capacity(asar::IO_BUF_SIZE, File::create(&tmp_path).ctx("Failed to create temporary Electron archive")?);
        let (mut hasher, mut stream) = (Sha256::new(), resp.bytes_stream());
        while let Some(chunk) = stream.next().await {
            let data = chunk.ctx("Electron archive download interrupted")?;
            hasher.update(&data);
            out.write_all(&data).ctx("Failed to write Electron archive")?;
        }
        out.flush().ctx("Failed to flush Electron archive")?;
        format!("{:x}", hasher.finalize())
    };
    if actual != expected {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Downloaded {archive_name} SHA-256 mismatch: expected {expected}, got {actual}"));
    }
    let _ = fs::remove_file(&archive_path);
    fs::rename(&tmp_path, &archive_path).ctx("Failed to commit downloaded Electron archive")?;
    if let Ok(stamp) = file_stamp(&archive_path) { SHA256_CACHE.insert_stamped(&archive_path, stamp, actual); }
    Ok(inspect_electron_cache(cache_dir, archive_name, None))
}

fn extract_zip_safely(archive_path: &Path, dest_dir: &Path) -> Result<(), String> {
    let file = File::open(archive_path).path_ctx("open ZIP", archive_path)?;
    let mut zip = ZipArchive::new(BufReader::with_capacity(asar::IO_BUF_SIZE, file)).path_ctx("open invalid ZIP archive", archive_path)?;
    fs::create_dir_all(dest_dir).path_ctx("create extract directory", dest_dir)?;
    let canonical_dest = fs::canonicalize(dest_dir).ctx("Failed to canonicalize extract directory")?;
    let mut copy_buf = vec![0u8; asar::IO_BUF_SIZE];
    #[cfg(unix)]
    let mut pending_symlinks = Vec::new();

    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).ctx(&format!("Failed to read ZIP entry #{i}"))?;
        let enclosed = entry.enclosed_name().ok_or_else(|| format!("Electron archive contains an unsafe path: {:?}", entry.name()))?;
        let target = canonical_dest.join(&enclosed);
        if entry.is_dir() { fs::create_dir_all(&target).ctx("Failed to create extracted directory")?; continue; }
        if let Some(p) = target.parent() { fs::create_dir_all(p).ctx("Failed to create parent directory")?; }
        #[cfg(unix)]
        if entry.is_symlink() {
            let mut link_target = String::new();
            entry.read_to_string(&mut link_target).path_ctx("read symlink target", &target)?;
            if !symlink_target_stays_inside(enclosed.parent().unwrap_or(Path::new("")), &link_target) {
                return Err(format!("Electron archive contains a symlink escaping the extract directory: {:?}", entry.name()));
            }
            pending_symlinks.push((target, link_target));
            continue;
        }
        let mut out = File::create(&target).path_ctx("create extracted file", &target)?;
        asar::copy_buffered(&mut entry, &mut out, &mut copy_buf).path_ctx("extract", &target)?;
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&target, fs::Permissions::from_mode(mode));
        }
    }
    #[cfg(unix)]
    for (target, link_target) in pending_symlinks {
        symlink(&link_target, &target).path_ctx("create extracted symlink", &target)?;
    }
    Ok(())
}

#[cfg(unix)]
fn symlink_target_stays_inside(link_dir: &Path, link_target: &str) -> bool {
    let mut depth = link_dir.components().filter(|c| matches!(c, std::path::Component::Normal(_))).count();
    for c in Path::new(link_target).components() {
        match c {
            std::path::Component::Normal(_) => depth += 1,
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir if depth > 0 => depth -= 1,
            _ => return false,
        }
    }
    true
}

fn copy_tree(source: &Path, destination: &Path) -> Result<(), String> {
    fs::create_dir_all(destination).path_ctx("create directory", destination)?;
    for entry in fs::read_dir(source).path_ctx("read directory", source)? {
        let entry = entry.ctx("Failed to read directory entry")?;
        let (src, dst) = (entry.path(), destination.join(entry.file_name()));
        let ft = entry.file_type().path_ctx("inspect", &src)?;
        if ft.is_dir() { copy_tree(&src, &dst)?; }
        else if ft.is_file() { fs::copy(&src, &dst).path_ctx("copy", &src)?; }
        else {
            #[cfg(unix)]
            if ft.is_symlink() { symlink(&fs::read_link(&src).path_ctx("read symlink", &src)?, &dst).path_ctx("create symlink", &dst)?; }
        }
    }
    Ok(())
}

fn plist_dict(entries: impl IntoIterator<Item = (&'static str, plist::Value)>) -> plist::Value {
    plist::Value::Dictionary(entries.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn rewrite_macos_info_plist_with_branding(
    plist_path: &Path,
    app_asar_header_sha256: &str,
    app_version: Option<&str>,
    has_custom_icon: bool,
    source_icon_name: Option<&str>,
) -> Result<(), String> {
    let mut info: plist::Value = plist::from_reader_xml(File::open(plist_path).path_ctx("open", plist_path)?).path_ctx("parse", plist_path)?;
    let dict = info.as_dictionary_mut().ok_or_else(|| "Electron Info.plist is not a dictionary".to_string())?;
    if dict.get("CFBundleVersion").and_then(plist::Value::as_string) != Some(EXPECTED_ELECTRON_VERSION) {
        return Err(format!("Expected Electron {EXPECTED_ELECTRON_VERSION} in the bundle Info.plist"));
    }
    dict.remove("LSUIElement");
    for (k, v) in [("CFBundleExecutable", DISPLAY_NAME), ("CFBundleDisplayName", DISPLAY_NAME), ("CFBundleName", DISPLAY_NAME), ("CFBundleIdentifier", MACOS_BUNDLE_IDENTIFIER)] {
        dict.insert(k.into(), v.into());
    }
    if let Some(ver) = app_version {
        dict.insert("CFBundleShortVersionString".into(), ver.into());
        dict.insert("CFBundleVersion".into(), ver.into());
    }
    if has_custom_icon {
        dict.insert("CFBundleIconFile".into(), "icon.icns".into());
    }
    if let Some(icon_name) = source_icon_name {
        dict.insert("CFBundleIconName".into(), icon_name.into());
    } else {
        dict.remove("CFBundleIconName");
    }
    dict.insert("ElectronAsarIntegrity".into(), plist_dict([("Resources/app.asar", plist_dict([("algorithm", "SHA256".into()), ("hash", app_asar_header_sha256.into())]))]));
    dict.insert("CFBundleURLTypes".into(), plist::Value::Array(vec![plist_dict([
        ("CFBundleTypeRole", "Editor".into()), ("CFBundleURLName", DISPLAY_NAME.into()),
        ("CFBundleURLSchemes", plist::Value::Array(vec![MACOS_URL_SCHEME.into()])),
    ])]));
    info.to_file_xml(plist_path).path_ctx("write", plist_path)
}

#[cfg(test)]
fn rewrite_macos_info_plist(plist_path: &Path, app_asar_header_sha256: &str) -> Result<(), String> {
    rewrite_macos_info_plist_with_branding(plist_path, app_asar_header_sha256, None, false, None)
}

fn brand_macos_helpers(frameworks_dir: &Path, version: &str) -> Result<Vec<PathBuf>, String> {
    let mut helpers = Vec::new();
    for &(suffix, id_suffix) in MACOS_HELPER_VARIANTS {
        let orig_name = format!("Electron Helper{suffix}");
        let orig_bundle = frameworks_dir.join(format!("{orig_name}.app"));
        if !orig_bundle.is_dir() { continue; }
        let next_name = format!("{DISPLAY_NAME} Helper{suffix}");
        let next_bundle = frameworks_dir.join(format!("{next_name}.app"));
        fs::rename(&orig_bundle, &next_bundle).path_ctx("rename helper bundle", &orig_bundle)?;
        let macos_dir = next_bundle.join("Contents/MacOS");
        let orig_bin = macos_dir.join(&orig_name);
        if orig_bin.is_file() {
            fs::rename(&orig_bin, macos_dir.join(&next_name)).path_ctx("rename helper executable", &orig_bin)?;
        }
        let plist_path = next_bundle.join("Contents/Info.plist");
        if plist_path.is_file() {
            let mut info: plist::Value = plist::from_file(&plist_path).path_ctx("parse helper Info.plist", &plist_path)?;
            if let Some(dict) = info.as_dictionary_mut() {
                dict.insert("CFBundleExecutable".into(), next_name.clone().into());
                dict.insert("CFBundleName".into(), next_name.clone().into());
                dict.insert("CFBundleDisplayName".into(), next_name.into());
                dict.insert("CFBundleIdentifier".into(), format!("{MACOS_BUNDLE_IDENTIFIER}.helper{id_suffix}").into());
                dict.insert("CFBundleVersion".into(), version.into());
            }
            info.to_file_xml(&plist_path).path_ctx("write helper Info.plist", &plist_path)?;
        }
        helpers.push(next_bundle);
    }
    Ok(helpers)
}

fn sign_macos_server_preserving_entitlements(original_server: &Path, target_server: &Path, scratch: &Path) -> Result<(), String> {
    let mut args: Vec<std::ffi::OsString> = vec![
        "--force".into(), "--sign".into(), "-".into(), "--timestamp=none".into(),
    ];
    if let Ok(meta) = Command::new("codesign").args(["-d", "--verbose=2"]).arg(original_server).output() {
        let stderr = String::from_utf8_lossy(&meta.stderr);
        if let Some(pos) = stderr.find("flags=0x") {
            let hex_part: String = stderr[pos + 8..].chars().take_while(|c| c.is_ascii_hexdigit()).collect();
            if u64::from_str_radix(&hex_part, 16).ok().is_some_and(|f| (f & 0x10000) != 0) {
                args.push("--options".into());
                args.push("runtime".into());
            }
        }
    }
    if let Ok(ent) = Command::new("codesign").args(["-d", "--entitlements", "-", "--xml"]).arg(original_server).output() {
        if ent.status.success() && ent.stdout.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'<') {
            if let Ok(mut val) = plist::from_bytes::<plist::Value>(&ent.stdout) {
                if let Some(dict) = val.as_dictionary_mut() {
                    for &key in TEAM_BOUND_ENTITLEMENTS { dict.remove(key); }
                }
                let ent_file = scratch.join("server-entitlements.plist");
                if val.to_file_xml(&ent_file).is_ok() {
                    args.push("--entitlements".into());
                    args.push(ent_file.into_os_string());
                }
            }
        }
    }
    args.push(target_server.as_os_str().to_os_string());
    let refs: Vec<&OsStr> = args.iter().map(std::ffi::OsString::as_os_str).collect();
    run_codesign(&refs)
}

fn sign_macos_bundle_inside_out(app: &Path, helpers: &[PathBuf]) -> Result<(), String> {
    let fw_dir = app.join("Contents/Frameworks");
    let electron_cur = fw_dir.join("Electron Framework.framework/Versions/Current");
    let mut targets: Vec<PathBuf> = Vec::new();
    for helper_name in ["app_shim_loader", "chrome_crashpad_handler"] {
        let p = electron_cur.join("Helpers").join(helper_name);
        if p.exists() { targets.push(p); }
    }
    if let Ok(libs) = fs::read_dir(electron_cur.join("Libraries")) {
        let mut dylibs: Vec<PathBuf> = libs.flatten().map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("dylib")).collect();
        dylibs.sort();
        targets.extend(dylibs);
    }
    if let Ok(entries) = fs::read_dir(&fw_dir) {
        let mut frameworks: Vec<PathBuf> = entries.flatten().map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("framework")).collect();
        frameworks.sort();
        targets.extend(frameworks);
    }
    targets.extend(helpers.iter().cloned());
    targets.push(app.to_path_buf());
    for target in &targets {
        run_codesign(&["--force".as_ref(), "--sign".as_ref(), "-".as_ref(), "--timestamp=none".as_ref(), target.as_os_str()])?;
    }
    run_codesign(&["--verify".as_ref(), "--deep".as_ref(), "--strict".as_ref(), app.as_os_str()])
}

fn run_codesign(arguments: &[&OsStr]) -> Result<(), String> {
    let out = Command::new("codesign").args(arguments).output()
        .map_err(|_| "Signing the Antigravity CPA copy requires the macOS `codesign` tool.".to_string())?;
    if out.status.success() { return Ok(()); }
    let detail = String::from_utf8_lossy(&out.stderr);
    Err(if detail.trim().is_empty() { format!("codesign failed ({})", out.status) } else { format!("codesign failed ({}): {}", out.status, detail.trim()) })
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

fn build_isolated_copy(is_win: bool, args: &BuildIsolatedCopyArgs<'_>) -> Result<BuildMetadata, String> {
    if !args.source_dir.is_dir() {
        return Err(format!("Antigravity source directory does not exist: {}", args.source_dir.display()));
    }
    let original_resources = args.source_dir.join(if is_win { "resources" } else { "Contents/Resources" });
    let (original_asar, original_server) = (
        original_resources.join("app.asar"),
        original_resources.join(if is_win { "bin/language_server.exe" } else { "bin/language_server" }),
    );
    if !original_asar.is_file() || !original_server.is_file() {
        return Err(if is_win { "Source directory is missing resources\\app.asar or resources\\bin\\language_server.exe" }
            else { "Source directory is missing Contents/Resources/app.asar or Contents/Resources/bin/language_server" }.into());
    }
    let output_exe = executable_path_for(args.output_dir);
    if is_isolated_copy_running(&output_exe) {
        return Err("Please close Antigravity CPA before rebuilding its copy.".into());
    }
    verify_electron_archive(args.electron_archive, args.electron_checksums)?;

    let source_version = read_package_version_from_asar(&original_asar)?
        .ok_or("app.asar package.json is missing version")?;
    let target = if is_win { BuildTarget::Windows } else { BuildTarget::Mac(detect_macos_arch(&original_server)?) };
    let layout = candidate_layout(&source_version, target.layouts())?;
    if is_win && !args.skip_strict_source_hashes {
        verify_windows_source(args.source_dir, &source_version)?;
    }

    let parent = args.output_dir.parent().ok_or_else(|| "Invalid output directory".to_string())?;
    fs::create_dir_all(parent).ctx("Failed to create output parent directory")?;
    let staging_root = parent.join(format!(".ecpa-antigravity-build-{}", uuid::Uuid::new_v4().simple()));
    fs::create_dir_all(&staging_root).ctx("Failed to create build staging directory")?;

    let result = (|| -> Result<BuildMetadata, String> {
        let app_root = staging_root.join("app");
        asar::extract_asar(&original_asar, &app_root)?;
        let pkg: serde_json::Value = serde_json::from_str(&fs::read_to_string(app_root.join("package.json")).ctx("Failed to read extracted package.json")?)
            .ctx("Failed to parse extracted package.json")?;
        let pkg_ver = pkg.get("version").and_then(serde_json::Value::as_str).unwrap_or("");
        if pkg_ver != source_version {
            return Err(format!("app.asar package version {pkg_ver:?} does not match inspected source {source_version:?}"));
        }

        let staged = staging_root.join("staged");
        extract_zip_safely(args.electron_archive, &staged)?;
        let (commit_dir, resources, metadata_dir, staged_server, macos_helpers, has_custom_icon, source_icon_name) = if is_win {
            let raw = fs::read_to_string(staged.join("version")).ctx("Electron archive is missing version file")?;
            let trimmed = raw.trim();
            if trimmed.strip_prefix('v').unwrap_or(trimmed) != EXPECTED_ELECTRON_VERSION {
                return Err(format!("Expected Electron {EXPECTED_ELECTRON_VERSION}, found {trimmed:?}"));
            }
            let electron_exe = staged.join("electron.exe");
            if !electron_exe.is_file() { return Err("Electron archive does not contain electron.exe".into()); }
            fs::rename(&electron_exe, staged.join(format!("{DISPLAY_NAME}.exe"))).ctx("Failed to rename electron.exe")?;
            let resources = staged.join("resources");
            fs::create_dir_all(resources.join("bin")).ctx("Failed to create staged resources/bin")?;
            let srv = resources.join("bin/language_server.exe");
            fs::copy(&original_server, &srv).ctx("Failed to copy language_server.exe to staging")?;
            for &(name, expected) in windows_helpers(&source_version) {
                let helper = original_resources.join("bin").join(name);
                if expected.is_some() || helper.is_file() {
                    fs::copy(&helper, resources.join("bin").join(name)).path_ctx("copy desktop helper", &helper)?;
                }
            }
            (staged.clone(), resources, staged, srv, Vec::new(), false, None)
        } else {
            let unpacked_app = staged.join("Electron.app");
            if !unpacked_app.join("Contents/MacOS").join(STOCK_ELECTRON_EXECUTABLE).is_file() {
                return Err(format!("Electron archive does not contain Electron.app/Contents/MacOS/{STOCK_ELECTRON_EXECUTABLE}"));
            }
            let bundle = staged.join(format!("{DISPLAY_NAME}.app"));
            fs::rename(&unpacked_app, &bundle).ctx("Failed to name the Electron bundle")?;
            let macos_dir = bundle.join("Contents/MacOS");
            fs::rename(macos_dir.join(STOCK_ELECTRON_EXECUTABLE), macos_dir.join(DISPLAY_NAME)).ctx("Failed to name the bundle executable")?;
            let resources = bundle.join("Contents/Resources");
            copy_tree(&original_resources.join("bin"), &resources.join("bin"))?;
            let mut has_custom_icon = false;
            if original_resources.join("icon.icns").is_file() {
                let _ = fs::remove_file(resources.join("electron.icns"));
                fs::copy(original_resources.join("icon.icns"), resources.join("icon.icns")).ctx("Failed to copy icon.icns")?;
                has_custom_icon = true;
            }
            let has_assets_car = if original_resources.join("Assets.car").is_file() {
                fs::copy(original_resources.join("Assets.car"), resources.join("Assets.car")).ctx("Failed to copy Assets.car")?;
                true
            } else { false };
            let source_icon_name = if has_assets_car {
                plist::from_file::<_, plist::Value>(args.source_dir.join("Contents/Info.plist")).ok()
                    .and_then(|v| v.as_dictionary()?.get("CFBundleIconName")?.as_string().map(str::to_string))
            } else { None };
            let helpers = brand_macos_helpers(&bundle.join("Contents/Frameworks"), &source_version)?;
            let srv = resources.join("bin/language_server");
            let server_arch = detect_macos_arch(&srv)?;
            if BuildTarget::Mac(server_arch) != target || detect_macos_arch(&macos_dir.join(DISPLAY_NAME))? != server_arch {
                return Err(format!("Electron architecture does not match the language server. Use {}.", BuildTarget::Mac(server_arch).archive_name()));
            }
            (bundle, resources.clone(), resources, srv, helpers, has_custom_icon, source_icon_name)
        };

        let _ = fs::remove_file(resources.join("default_app.asar"));
        js_patch::install_bridge_runtime(&app_root, args.bridge_config_path, args.diagnostics_dir, args.profile_dir)?;
        let app_asar = resources.join("app.asar");
        asar::pack_asar(&app_root, &app_asar, Some("node_modules/chrome-devtools-mcp"))?;
        let patch = if args.skip_binary_patch {
            binary_patch::BinaryPatchReport::default()
        } else {
            binary_patch::patch_language_server(&staged_server, layout, is_win)
                .map_err(|err| format!("Antigravity {source_version}: {err}"))?
        };
        if !is_win {
            rewrite_macos_info_plist_with_branding(
                &commit_dir.join("Contents/Info.plist"),
                &asar::header_sha256(&app_asar)?,
                Some(&source_version),
                has_custom_icon,
                source_icon_name.as_deref(),
            )?;
        }

        let metadata = BuildMetadata {
            version: source_version,
            source_path: args.source_dir.to_string_lossy().into_owned(),
            built_at: chrono::Utc::now().to_rfc3339(),
            executable_path: output_exe.to_string_lossy().into_owned(),
            bridge_config_path: args.bridge_config_path.to_string_lossy().into_owned(),
            login_isolated: patch.login_isolated,
            context_cap_lifted: patch.context_cap_lifted,
            renderer_patched: patch.renderer_patched,
        };
        fs::write(metadata_dir.join(BUILD_METADATA_FILE), serde_json::to_string_pretty(&metadata).ctx("Failed to serialize build metadata")?)
            .ctx("Failed to write build metadata")?;
        if !is_win && !args.skip_codesign {
            sign_macos_server_preserving_entitlements(&original_server, &staged_server, &staging_root)?;
            run_codesign(&["--verify".as_ref(), "--strict".as_ref(), staged_server.as_os_str()])?;
            sign_macos_bundle_inside_out(&commit_dir, &macos_helpers)?;
        }
        if is_isolated_copy_running(&output_exe) {
            return Err("Please close Antigravity CPA before rebuilding its copy.".into());
        }
        if args.output_dir.exists() {
            fs::remove_dir_all(args.output_dir).map_err(|e| format!("Failed to replace existing isolated copy '{}' (make sure Antigravity CPA is closed): {e}", args.output_dir.display()))?;
        }
        fs::rename(&commit_dir, args.output_dir).ctx("Failed to commit built isolated copy")?;
        Ok(metadata)
    })();

    let _ = fs::remove_dir_all(&staging_root);
    result
}

pub(crate) fn build_isolated_copy_for_host(args: &BuildIsolatedCopyArgs<'_>) -> Result<BuildMetadata, String> {
    if cfg!(target_os = "windows") { build_isolated_copy(true, args) }
    else if cfg!(target_os = "macos") { build_isolated_copy(false, args) }
    else { Err("Antigravity CPA copy building is only supported on Windows x64 and macOS (Apple Silicon / Intel).".into()) }
}

#[cfg(test)]
pub(crate) fn build_isolated_windows_copy(args: &BuildIsolatedCopyArgs<'_>) -> Result<BuildMetadata, String> { build_isolated_copy(true, args) }
#[cfg(test)]
pub(crate) fn build_isolated_macos_copy(args: &BuildIsolatedCopyArgs<'_>) -> Result<BuildMetadata, String> { build_isolated_copy(false, args) }

fn build_metadata_path(output_dir: &Path) -> PathBuf {
    let root = output_dir.join(BUILD_METADATA_FILE);
    if root.is_file() || !cfg!(target_os = "macos") { root } else { output_dir.join("Contents/Resources").join(BUILD_METADATA_FILE) }
}

fn read_build_metadata(output_dir: &Path) -> Option<BuildMetadata> {
    fs::read_to_string(build_metadata_path(output_dir)).ok().and_then(|r| serde_json::from_str(&r).ok())
}

static PROCESS_SYS: LazyLock<Mutex<sysinfo::System>> = LazyLock::new(|| Mutex::new(sysinfo::System::new()));

/// Refreshes a pooled `sysinfo::System` once with minimal metadata (`OnlyIfNotSet` exe when needed).
pub(crate) fn with_process_snapshot<T>(need_exe: bool, f: impl FnOnce(&sysinfo::System) -> T) -> T {
    let kind = if need_exe {
        sysinfo::ProcessRefreshKind::nothing().with_exe(sysinfo::UpdateKind::OnlyIfNotSet)
    } else {
        sysinfo::ProcessRefreshKind::nothing()
    };
    if let Ok(mut sys) = PROCESS_SYS.lock() {
        sys.refresh_processes_specifics(sysinfo::ProcessesToUpdate::All, true, kind);
        return f(&sys);
    }
    let mut sys = sysinfo::System::new();
    sys.refresh_processes_specifics(sysinfo::ProcessesToUpdate::All, true, kind);
    f(&sys)
}

/// Checks whether the isolated copy executable is running, filtering basename before `canonicalize`.
pub(crate) fn is_isolated_copy_running_in(sys: &sysinfo::System, executable: &Path) -> bool {
    if !executable.is_file() { return false; }
    let (Some(target_name), Ok(canonical_target)) = (executable.file_name(), fs::canonicalize(executable)) else { return false; };
    sys.processes().values().any(|proc| {
        proc.exe().is_some_and(|exe| {
            let basename_ok = exe.file_name().is_some_and(|n| {
                if cfg!(target_os = "windows") { n.to_string_lossy().eq_ignore_ascii_case(&target_name.to_string_lossy()) } else { n == target_name }
            });
            basename_ok && fs::canonicalize(exe).ok().is_some_and(|p| p == canonical_target)
        })
    })
}

pub(crate) fn is_isolated_copy_running(executable: &Path) -> bool {
    executable.is_file() && with_process_snapshot(true, |sys| is_isolated_copy_running_in(sys, executable))
}

pub(crate) fn inspect_built_copy_and_original(
    output_dir: &Path,
    check_original: impl FnOnce(&sysinfo::System) -> bool,
) -> (BuiltCopyStatus, bool) {
    let (exe, metadata) = (executable_path_for(output_dir), read_build_metadata(output_dir));
    let built = exe.is_file() && metadata.is_some();
    let (running, original_running) = with_process_snapshot(built || cfg!(target_os = "macos"), |sys| {
        (built && is_isolated_copy_running_in(sys, &exe), check_original(sys))
    });
    (
        BuiltCopyStatus {
            output_dir: output_dir.to_string_lossy().into_owned(),
            built,
            arch_mismatch: built && cfg!(target_os = "macos") && matches!(
                (detect_macos_arch(&exe), detect_macos_arch(&output_dir.join("Contents/Resources/bin/language_server"))),
                (Ok(exe_arch), Ok(server_arch)) if exe_arch != server_arch
            ),
            executable_path: exe.to_string_lossy().into_owned(),
            running,
            metadata,
        },
        original_running,
    )
}

#[cfg(all(test, target_os = "macos"))]
pub(crate) fn inspect_built_copy(output_dir: &Path) -> BuiltCopyStatus {
    inspect_built_copy_and_original(output_dir, |_| false).0
}

pub(crate) fn spawn_detached(program: impl AsRef<OsStr>, args: &[&OsStr]) -> std::io::Result<()> {
    Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(|_| ())
}

pub(crate) fn launch_isolated_copy(output_dir: &Path) -> Result<(), String> {
    let exe = executable_path_for(output_dir);
    if !exe.is_file() || read_build_metadata(output_dir).is_none() {
        return Err("Isolated Antigravity CPA copy is not built yet.".into());
    }
    if cfg!(target_os = "macos") {
        spawn_detached("open", &[output_dir.as_os_str()]).ctx("Failed to launch Antigravity CPA")
    } else {
        spawn_detached(&exe, &[]).path_ctx("launch", &exe)
    }
}

pub(crate) fn remove_isolated_copy(output_dir: &Path) -> Result<(), String> {
    if !output_dir.exists() { return Ok(()); }
    if !build_metadata_path(output_dir).is_file() {
        return Err("Refusing to remove directory: missing Antigravity CPA build metadata marker.".into());
    }
    if is_isolated_copy_running(&executable_path_for(output_dir)) {
        return Err("Please close Antigravity CPA before removing its copy.".into());
    }
    fs::remove_dir_all(output_dir).ctx("Failed to remove isolated copy")
}

#[cfg(test)]
mod tests;
