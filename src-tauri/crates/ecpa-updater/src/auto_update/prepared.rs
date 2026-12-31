//! Durable, verified payloads. Their metadata never contains GUI credentials.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PreparedUpdate {
    pub version: String,
    pub origin: String,
    pub executable: PathBuf,
    pub payload: Payload,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(super) enum Payload {
    App { descriptor: Box<app_update::UpdateDescriptor>, files: Vec<CheckedFile> },
    Core {
        staging_dir: PathBuf, binary_relative_path: PathBuf, asset_name: String, binary_sha256: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        manual_install_id: Option<String>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct CheckedFile {
    path: PathBuf,
    sha256: String,
}

pub(super) fn origin(config: &GuiConfigFile, target: &str) -> String {
    let settings = (config.selected_download_candidate().key(), &config.proxy_url);
    let identity = if target == "app" {
        serde_json::to_vec(&("app-stable-v3", settings))
    } else {
        serde_json::to_vec(&settings)
    }
    .expect("string tuple serializes");
    format!("{:x}", Sha256::digest(identity))
}

fn record_path(base: &Path, target: &str) -> Result<PathBuf, String> {
    ensure!(matches!(target, "app" | "core"), "Invalid update target");
    Ok(base.join(format!("automatic-update-{target}.json")))
}

const CORE_PAYLOADS: &str = "automatic-update-payloads";

pub(super) fn core_cache_root() -> Result<PathBuf, String> {
    Ok(core_base_dir()?.join(CORE_PAYLOADS))
}

impl PreparedUpdate {
    pub fn target(&self) -> &'static str {
        match self.payload { Payload::App { .. } => "app", Payload::Core { .. } => "core" }
    }
    pub fn matches(&self, config: &GuiConfigFile) -> bool {
        self.origin == origin(config, self.target()) && config.auto_update.includes(self.target())
    }
    pub fn matches_installed_core(&self, dir: &Path) -> bool {
        let Payload::Core { manual_install_id, .. } = &self.payload else { return false };
        read_core_metadata(dir).is_some_and(|installed| installed.manual_install_id == *manual_install_id)
    }
    pub fn load(target: &str) -> Result<Option<Self>, String> { Self::load_at(&core_base_dir()?, target) }
    pub fn load_at(base: &Path, target: &str) -> Result<Option<Self>, String> {
        match fs::read(record_path(base, target)?) {
            Ok(bytes) => {
                let prepared: Self = serde_json::from_slice(&bytes).ctx("Invalid prepared update")?;
                ensure!(
                    prepared.target() == target && semver::Version::parse(prepared.version.trim_start_matches('v')).is_ok(),
                    "Invalid prepared update target or version"
                );
                Ok(Some(prepared))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("Cannot read prepared update: {e}")),
        }
    }
    pub fn save_at(&self, base: &Path) -> Result<(), String> {
        write_bytes_atomically(&record_path(base, self.target())?, &serde_json::to_vec(self).map_err(|e| e.to_string())?)
    }
    pub fn validate_files(&self) -> Result<(), String> {
        self.validate_files_at(&env::current_exe().map_err(|e| e.to_string())?, &core_cache_root()?)
    }
    pub(super) fn validate_files_at(&self, executable: &Path, core_root: &Path) -> Result<(), String> {
        ensure!(
            fs::canonicalize(&self.executable).map_err(|e| e.to_string())?
                == fs::canonicalize(executable).map_err(|e| e.to_string())?,
            "Application location changed since the update was downloaded"
        );
        match &self.payload {
            Payload::Core { staging_dir, binary_relative_path, binary_sha256, .. } => {
                let root = fs::canonicalize(core_root).map_err(|e| e.to_string())?;
                let staged = fs::canonicalize(staging_dir).map_err(|e| e.to_string())?;
                ensure!(staged.parent() == Some(root.as_path()) && safe_relative(binary_relative_path), "Prepared core path is out of bounds");
                let binary = fs::canonicalize(staged.join(binary_relative_path)).map_err(|e| e.to_string())?;
                ensure!(
                    binary.starts_with(&staged)
                        && find_core_binary(&staged).and_then(|p| fs::canonicalize(p).ok()).as_ref() == Some(&binary),
                    "Prepared core binary is out of bounds"
                );
                ensure!(sha256_file(&binary)? == *binary_sha256, "Prepared core checksum mismatch");
            }
            Payload::App { descriptor, files } => {
                ensure!(normalize_version(descriptor.target_version()) == normalize_version(&self.version), "Prepared application version mismatch");
                descriptor.validate_cached(executable)?;
                let expected = descriptor.protected_files();
                ensure!(
                    files.len() == expected.len() && expected.iter().all(|p| files.iter().any(|f| f.path == *p)),
                    "Prepared update has incomplete verification records"
                );
                for file in files {
                    ensure!(sha256_file(&file.path)? == file.sha256, "Prepared application checksum mismatch");
                }
            }
        }
        Ok(())
    }
    pub fn discard(&self) -> Result<(), String> {
        Self::remove_record(self.target())?;
        self.cleanup_payload();
        Ok(())
    }
    pub fn discard_core_at(base: &Path) -> Result<(), String> {
        let cached = Self::load_at(base, "core");
        Self::remove_record_at(base, "core")?;
        if let Some(cached) = cached? { cached.remove_core_payload_at(base)?; }
        Ok(())
    }
    pub fn cleanup_payload(&self) {
        if let Ok(base) = core_base_dir() { self.cleanup_payload_at(&base); }
    }
    fn remove_core_payload_at(&self, base: &Path) -> Result<(), String> {
        let Payload::Core { staging_dir, .. } = &self.payload else { return Ok(()) };
        let path = match fs::canonicalize(staging_dir) {
            Ok(path) => path,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("Cannot locate queued kernel files: {e}")),
        };
        let root = fs::canonicalize(base.join(CORE_PAYLOADS)).ctx("Cannot locate the kernel update cache")?;
        ensure!(path.parent() == Some(root.as_path()), "Prepared core path is out of bounds");
        fs::remove_dir_all(path).ctx("Cannot remove queued kernel files")
    }
    pub(super) fn cleanup_payload_at(&self, base: &Path) {
        match &self.payload {
            Payload::Core { .. } => { let _ = self.remove_core_payload_at(base); }
            Payload::App { descriptor, .. } => {
                if portable_update_ack_argument().is_none()
                    && ecpa_core::in_place_update_finalize_argument().is_none()
                    && env::current_exe().is_ok_and(|exe| descriptor.validate_cached(&exe).is_ok())
                {
                    let _ = fs::remove_dir_all(descriptor.work_dir());
                }
            }
        }
    }
    pub fn remove_record(target: &str) -> Result<(), String> {
        Self::remove_record_at(&core_base_dir()?, target)
    }
    fn remove_record_at(base: &Path, target: &str) -> Result<(), String> {
        match fs::remove_file(record_path(base, target)?) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("Cannot remove prepared update record: {e}")),
        }
    }
}

fn safe_relative(path: &Path) -> bool {
    !path.as_os_str().is_empty() && path.components().all(|part| matches!(part, Component::Normal(_)))
}

pub(super) fn capture_app(
    config: &GuiConfigFile,
    descriptor: &app_update::UpdateDescriptor,
) -> Result<PreparedUpdate, String> {
    let executable = env::current_exe().map_err(|e| e.to_string())?;
    descriptor.validate_cached(&executable)?;
    let files = descriptor
        .protected_files()
        .into_iter()
        .map(|path| sha256_file(&path).map(|sha256| CheckedFile { path, sha256 }))
        .collect::<Result<_, _>>()?;
    Ok(PreparedUpdate {
        version: descriptor.target_version().to_string(),
        origin: origin(config, "app"),
        executable,
        payload: Payload::App { descriptor: Box::new(descriptor.clone()), files },
    })
}

pub(super) fn capture_core(
    config: &GuiConfigFile,
    staged: core_runtime::StagedCoreInstall,
) -> Result<PreparedUpdate, String> {
    let manual_install_id = read_core_metadata(&staged.install_dir)
        .ok_or("Cannot identify the installed kernel while caching an update")?.manual_install_id;
    let root = core_cache_root()?;
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let unique = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e| e.to_string())?.as_nanos();
    let destination = root.join(format!("core-{}-{unique}", std::process::id()));
    match fs::remove_file(staged.staging_dir.join(CORE_CONFIG_FILE)) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    let binary_sha256 = sha256_file(&staged.staging_dir.join(&staged.binary_relative_path))?;
    fs::rename(&staged.staging_dir, &destination).ctx("Cannot cache core update")?;
    Ok(PreparedUpdate {
        version: staged.version,
        origin: origin(config, "core"),
        executable: env::current_exe().map_err(|e| e.to_string())?,
        payload: Payload::Core {
            staging_dir: destination,
            manual_install_id,
            binary_relative_path: staged.binary_relative_path,
            asset_name: staged.asset_name,
            binary_sha256,
        },
    })
}

#[cfg(all(test, any(windows, target_os = "linux")))]
mod tests {
    use super::*;

    #[test]
    fn persisted_application_is_revalidated_before_the_next_startup() {
        let root = unique_test_temp_path("automatic-update-app-cache");
        let (app, work) = (root.join("app"), root.join("EasyCLIProxyAPI-update-cache-test"));
        let staging = work.join("staging");
        fs::create_dir_all(&app).unwrap();
        fs::create_dir_all(staging.join("cpa-core")).unwrap();
        let executable = app.join(PORTABLE_APP_BINARY);
        let helper = work.join(AppUpdateVariant::Desktop.updater_helper_name());
        let archive = if cfg!(windows) {
            "CLIProxyAPI_8.0.99_windows_amd64.zip"
        } else {
            "CLIProxyAPI_8.0.99_linux_amd64.tar.gz"
        };
        for (path, data) in [
            (executable.clone(), b"fake old app, never executed".as_slice()),
            (helper.clone(), b"fake helper, never executed".as_slice()),
            (staging.join(PORTABLE_APP_BINARY), b"new app".as_slice()),
            (staging.join(PORTABLE_APP_MANIFEST_FILE), b"new manifest".as_slice()),
            (staging.join(CORE_VERSION_FILE), b"8.0.99".as_slice()),
            (staging.join("cpa-core").join(archive), b"fake core archive".as_slice()),
        ] {
            fs::write(path, data).unwrap();
        }
        let descriptor = PortableUpdateDescriptor {
            parent_pid: 1,
            current_exe: executable.clone(),
            staged_exe: staging.join(PORTABLE_APP_BINARY),
            current_manifest: app.join(PORTABLE_APP_MANIFEST_FILE),
            staged_manifest: staging.join(PORTABLE_APP_MANIFEST_FILE),
            backup_exe: app.join(AppUpdateVariant::Desktop.backup_binary_name()),
            backup_manifest: app.join(".portable-app.json.update-backup"),
            current_core_version: app.join(CORE_VERSION_FILE),
            staged_core_version: staging.join(CORE_VERSION_FILE),
            backup_core_version: app.join(".core-version.txt.update-backup"),
            staged_core_archive: staging.join("cpa-core").join(archive),
            target_core_archive: app.join("cpa-core").join(archive),
            install_core_archive: true,
            ack_path: work.join("update-started.ack"),
            work_dir: work.clone(),
            target_version: "0.3.112".into(),
            preserve_core: true,
            application: None,
            relaunch_args: Vec::new(),
        };
        let mut refreshed = descriptor.clone();
        refreshed.refresh();
        assert_eq!(refreshed.parent_pid, std::process::id());
        assert!(refreshed.install_core_archive);
        fs::create_dir_all(app.join("cpa-core")).unwrap();
        fs::write(&refreshed.target_core_archive, b"already installed manually").unwrap();
        refreshed.refresh();
        assert!(!refreshed.install_core_archive);
        assert_eq!(descriptor.parent_pid, 1);
        let files = descriptor.protected_files().into_iter()
            .map(|path| CheckedFile { sha256: sha256_file(&path).unwrap(), path }).collect();
        let cached = PreparedUpdate {
            version: "0.3.112".into(),
            origin: origin(&GuiConfigFile::default(), "app"),
            executable: executable.clone(),
            payload: Payload::App { descriptor: Box::new(descriptor), files },
        };
        let mut legacy = serde_json::to_value(&cached).unwrap();
        legacy["payload"]["helper"] = serde_json::json!(&helper);
        legacy["payload"]["work_dir"] = serde_json::json!(&work);
        legacy["payload"]["preserve_core"] = serde_json::json!(true);
        serde_json::from_value::<PreparedUpdate>(legacy).unwrap().validate_files_at(&executable, &root).unwrap();
        cached.save_at(&root).unwrap();
        drop(cached);
        let mut restored = PreparedUpdate::load_at(&root, "app").unwrap().unwrap();
        restored.validate_files_at(&executable, &root).unwrap();
        assert!(!root.join("EasyCLIProxyAPI-update-cache-test/update-descriptor.json").exists());
        restored.version = "0.3.113".into();
        assert!(restored.validate_files_at(&executable, &root).unwrap_err().contains("version mismatch"));
        restored.version = "0.3.112".into();
        fs::write(&helper, b"tampered helper").unwrap();
        assert!(restored.validate_files_at(&executable, &root).unwrap_err().contains("checksum mismatch"));
        fs::write(&helper, b"fake helper, never executed").unwrap();
        if let Payload::App { files, .. } = &mut restored.payload { files.pop(); }
        assert!(restored.validate_files_at(&executable, &root).unwrap_err().contains("incomplete verification"));
        fs::remove_file(staging.join(PORTABLE_APP_BINARY)).unwrap();
        assert!(restored.validate_files_at(&executable, &root).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
