use super::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{LazyLock, OnceLock, RwLock};

#[cfg(any(target_os = "linux", test))]
pub(crate) struct LinuxDesktopEntry {
    pub(crate) file_name_lower: String,
    pub(crate) fields: Vec<(String, String)>,
    pub(crate) exec_target: Option<LinuxDesktopExecTarget>,
}

#[cfg(any(target_os = "linux", test))]
pub(crate) struct LinuxDesktopIndex {
    pub(crate) entries: Vec<LinuxDesktopEntry>,
    pub(crate) appimages: Vec<PathBuf>,
}

#[cfg(any(target_os = "linux", test))]
impl LinuxDesktopIndex {
    pub(crate) fn scan(data_directories: &[PathBuf], appimage_directories: &[PathBuf]) -> Self {
        let mut entries = Vec::new();
        for data_directory in data_directories {
            let applications = data_directory.join("applications");
            let mut paths = fs::read_dir(applications)
                .ok()
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("desktop"))
                })
                .collect::<Vec<_>>();
            paths.sort();
            for path in paths {
                let Ok(content) = fs::read_to_string(&path) else {
                    continue;
                };
                let file_name_lower = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let fields = desktop_entry_fields(&content);
                let exec_target = parse_linux_desktop_exec(&content);
                entries.push(LinuxDesktopEntry {
                    file_name_lower,
                    fields,
                    exec_target,
                });
            }
        }
        let mut appimages = Vec::new();
        for directory in appimage_directories {
            let Ok(read_dir) = fs::read_dir(directory) else {
                continue;
            };
            let mut files = read_dir
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.is_file()
                        && path
                            .extension()
                            .and_then(|ext| ext.to_str())
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("appimage"))
                })
                .collect::<Vec<_>>();
            files.sort();
            appimages.extend(files);
        }
        Self { entries, appimages }
    }
}

pub(crate) struct DiscoveryContext {
    pub(crate) home: PathBuf,
    exec_dirs: OnceLock<Arc<Vec<PathBuf>>>,
    workbuddy_desktop: OnceLock<Option<PathBuf>>,
    workbuddy_home_cache: OnceLock<PathBuf>,
    #[cfg(target_os = "linux")]
    linux_desktop_index: OnceLock<Arc<LinuxDesktopIndex>>,
    #[cfg(target_os = "windows")]
    windows_uninstall: OnceLock<Arc<Vec<WindowsUninstallEntry>>>,
    #[cfg(target_os = "windows")]
    windows_appx: OnceLock<Arc<Vec<WindowsAppxPackage>>>,
    version_probes: Mutex<HashMap<PathBuf, Option<String>>>,
}

impl DiscoveryContext {
    pub(crate) fn new(home: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            home,
            exec_dirs: OnceLock::new(),
            workbuddy_desktop: OnceLock::new(),
            workbuddy_home_cache: OnceLock::new(),
            #[cfg(target_os = "linux")]
            linux_desktop_index: OnceLock::new(),
            #[cfg(target_os = "windows")]
            windows_uninstall: OnceLock::new(),
            #[cfg(target_os = "windows")]
            windows_appx: OnceLock::new(),
            version_probes: Mutex::new(HashMap::new()),
        })
    }

    pub(crate) fn executable_directories(&self) -> Arc<Vec<PathBuf>> {
        Arc::clone(
            self.exec_dirs
                .get_or_init(|| Arc::new(compute_agent_executable_directories(&self.home))),
        )
    }

    pub(crate) fn workbuddy_desktop_executable(&self) -> Option<PathBuf> {
        self.workbuddy_desktop
            .get_or_init(|| compute_workbuddy_desktop_executable(&self.home))
            .clone()
    }

    pub(crate) fn workbuddy_home(&self) -> PathBuf {
        self.workbuddy_home_cache
            .get_or_init(|| compute_workbuddy_home(&self.home))
            .clone()
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn linux_desktop_index(&self) -> Arc<LinuxDesktopIndex> {
        Arc::clone(self.linux_desktop_index.get_or_init(|| {
            let data_dirs = linux_desktop_data_directories(&self.home);
            let appimage_dirs = linux_desktop_appimage_directories(&self.home);
            Arc::new(LinuxDesktopIndex::scan(&data_dirs, &appimage_dirs))
        }))
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn windows_uninstall_entries(&self) -> Arc<Vec<WindowsUninstallEntry>> {
        Arc::clone(
            self.windows_uninstall
                .get_or_init(|| Arc::new(scan_windows_uninstall_entries())),
        )
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn windows_appx_packages(&self) -> Arc<Vec<WindowsAppxPackage>> {
        Arc::clone(
            self.windows_appx
                .get_or_init(|| Arc::new(scan_windows_appx_packages())),
        )
    }

    pub(crate) fn cached_version_probe(
        &self,
        path: &Path,
        probe: impl FnOnce() -> Option<String>,
    ) -> Option<String> {
        if let Ok(guard) = self.version_probes.lock() {
            if let Some(hit) = guard.get(path) {
                return hit.clone();
            }
        }
        let result = probe();
        if let Ok(mut guard) = self.version_probes.lock() {
            guard.insert(path.to_path_buf(), result.clone());
        }
        result
    }
}

thread_local! {
    static ACTIVE_DISCOVERY_CTX: RefCell<Option<Arc<DiscoveryContext>>> = const { RefCell::new(None) };
}

pub(crate) fn with_discovery_context<R>(ctx: Arc<DiscoveryContext>, f: impl FnOnce() -> R) -> R {
    struct Reset(Option<Arc<DiscoveryContext>>);
    impl Drop for Reset {
        fn drop(&mut self) {
            ACTIVE_DISCOVERY_CTX.with(|cell| {
                *cell.borrow_mut() = self.0.take();
            });
        }
    }
    let prev = ACTIVE_DISCOVERY_CTX.with(|cell| cell.borrow_mut().replace(ctx));
    let _reset = Reset(prev);
    f()
}

pub(crate) fn active_discovery_context_for(home: &Path) -> Option<Arc<DiscoveryContext>> {
    ACTIVE_DISCOVERY_CTX.with(|cell| {
        cell.borrow()
            .as_ref()
            .filter(|ctx| ctx.home == home)
            .cloned()
    })
}

#[cfg(target_os = "windows")]
pub(crate) fn active_discovery_context() -> Option<Arc<DiscoveryContext>> {
    ACTIVE_DISCOVERY_CTX.with(|cell| cell.borrow().clone())
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct VersionProbeStamp {
    path: PathBuf,
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    ino: u64,
    #[cfg(unix)]
    ctime: i64,
    #[cfg(unix)]
    ctime_nsec: i64,
}

impl VersionProbeStamp {
    fn from_path(path: &Path) -> Option<Self> {
        let meta = fs::metadata(path).ok()?;
        if !meta.is_file() {
            return None;
        }
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Some(Self {
            path: path.to_path_buf(),
            len: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            ino: meta.ino(),
            #[cfg(unix)]
            ctime: meta.ctime(),
            #[cfg(unix)]
            ctime_nsec: meta.ctime_nsec(),
        })
    }
}

const MAX_GLOBAL_VERSION_CACHE: usize = 128;

static GLOBAL_VERSION_PROBE_CACHE: LazyLock<RwLock<HashMap<VersionProbeStamp, String>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

pub(crate) fn cached_global_version_probe(
    path: &Path,
    probe: impl FnOnce() -> Option<String>,
) -> Option<String> {
    let Some(stamp) = VersionProbeStamp::from_path(path) else {
        return probe();
    };
    if let Ok(guard) = GLOBAL_VERSION_PROBE_CACHE.read() {
        if let Some(hit) = guard.get(&stamp) {
            return Some(hit.clone());
        }
    }
    let result = probe();
    if let Some(version) = result.as_ref() {
        if let Ok(mut guard) = GLOBAL_VERSION_PROBE_CACHE.write() {
            if guard.len() >= MAX_GLOBAL_VERSION_CACHE {
                guard.clear();
            }
            guard.insert(stamp, version.clone());
        }
    }
    result
}

#[cfg(all(test, unix))]
mod bench {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn clear_version_cache_for(root: &Path) {
        if let Ok(mut guard) = GLOBAL_VERSION_PROBE_CACHE.write() {
            guard.retain(|stamp, _| !stamp.path.starts_with(root));
        }
    }

    fn write_file(path: &Path, content: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    fn write_mock_cli(bin_dir: &Path, name: &str, version: &str) {
        let path = bin_dir.join(name);
        write_file(&path, &format!("#!/bin/sh\necho \"{name} {version}\"\n"));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn bench_discovery_single_pass_speedup() {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let root = env::temp_dir().join(format!(
            "ecpa-bench-discovery-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _guard = TempDir(root.clone());
        let home = root.join("home");
        let bin_dir = home.join(".local/bin");
        fs::create_dir_all(&bin_dir).unwrap();

        let keys = [
            "sk-bench-key-1",
            "sk-bench-key-2",
            "sk-bench-key-3",
            "sk-bench-key-4",
            "sk-bench-key-5",
        ];
        let active_key = keys[4];
        let port = 8317_u16;

        // Seed hermetic mock CLI binaries in temp bin dir so host PATH binaries are never executed
        let mock_exe = |client: AgentClient| -> Option<PathBuf> {
            let name = match client {
                AgentClient::ClaudeCode => "claude",
                AgentClient::Codex => "codex",
                AgentClient::OpenCode => "opencode",
                AgentClient::OpenClaw => "openclaw",
                AgentClient::Hermes => "hermes",
                AgentClient::DeepSeekHarness => "dsh",
                AgentClient::AntigravityCli => "agy",
                AgentClient::CopilotCli => "copilot",
                AgentClient::VscodeCopilot => "code",
                AgentClient::KimiCode => "kimi",
                AgentClient::GrokBuild => "grok",
                AgentClient::Omp => "omp",
                _ => return None,
            };
            Some(bin_dir.join(name))
        };
        for cli in [
            "claude", "codex", "opencode", "openclaw", "hermes", "dsh", "agy", "copilot", "code",
            "kimi", "grok", "omp",
        ] {
            write_mock_cli(&bin_dir, cli, "2.4.1");
        }

        // Seed 40 Linux .desktop entries so LinuxDesktopIndex scan is exercised
        let apps_dir = home.join(".local/share/applications");
        for i in 0..40 {
            write_file(
                &apps_dir.join(format!("app-{i:02}.desktop")),
                &format!("[Desktop Entry]\nType=Application\nName=Sample App {i}\nExec=/usr/bin/sample-{i} %U\n"),
            );
        }

        // Seed realistic configs matched by the 5th API key
        let pid = MANAGED_AGENT_PROVIDER_ID;
        write_file(
            &home.join(".claude/settings.json"),
            &format!(
                r#"{{"env":{{"ANTHROPIC_BASE_URL":"http://127.0.0.1:{port}","ANTHROPIC_AUTH_TOKEN":"{active_key}","ANTHROPIC_MODEL":"claude-sonnet-4-5","{CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY_ENV}":"1","{CLAUDE_CODE_AUTO_MODE_SERVER_ENV}":"0"}}}}"#
            ),
        );
        write_file(
            &home.join(".hermes/config.yaml"),
            &format!(
                "model:\n  provider: {pid}\n  default: gpt-5\ncustom_providers:\n  - name: {pid}\n    base_url: http://127.0.0.1:{port}/v1\n    api_key: {active_key}\n"
            ),
        );
        write_file(
            &home.join(".config/opencode/opencode.json"),
            &format!(
                r#"{{"model":"{pid}/claude-sonnet-4-5","provider":{{"{pid}":{{"options":{{"baseURL":"http://127.0.0.1:{port}/v1","apiKey":"{active_key}"}},"models":{{"claude-sonnet-4-5":{{}}}}}}}}}}"#
            ),
        );
        write_file(
            &home.join(".openclaw/openclaw.json"),
            &format!(
                r#"{{"agents":{{"defaults":{{"model":{{"primary":"{pid}/gpt-5"}}}}}},"models":{{"providers":{{"{pid}":{{"baseUrl":"http://127.0.0.1:{port}/v1","apiKey":"{active_key}","models":[{{"id":"gpt-5","name":"gpt-5"}}]}}}}}}}}"#
            ),
        );
        write_file(
            &home.join(".kimi/config.toml"),
            &format!(
                "default_model = \"{pid}/gpt-5\"\n[providers.{pid}]\ntype = \"openai\"\nbase_url = \"http://127.0.0.1:{port}/v1\"\napi_key = \"{active_key}\"\n[models.\"{pid}/gpt-5\"]\nprovider = \"{pid}\"\nmodel = \"gpt-5\"\n"
            ),
        );

        let snapshot = |statuses: &[AgentConfigStatus]| -> Vec<_> {
            statuses
                .iter()
                .map(|s| {
                    (
                        s.id.clone(),
                        s.configured,
                        s.current_api_key.clone(),
                        s.version.clone(),
                    )
                })
                .collect()
        };

        const CLIENTS: &[AgentClient] = &[
            AgentClient::ClaudeCode,
            AgentClient::ClaudeDesktop,
            AgentClient::Codex,
            AgentClient::OpenCode,
            AgentClient::OpenClaw,
            AgentClient::Hermes,
            AgentClient::DeepSeekHarness,
            AgentClient::ZCode,
            AgentClient::WorkBuddy,
            AgentClient::StepCode,
            AgentClient::AntigravityCli,
            AgentClient::CopilotCli,
            AgentClient::VscodeCopilot,
            AgentClient::KimiCode,
            AgentClient::GrokBuild,
            AgentClient::Omp,
        ];

        // 1) Simulated pre-optimization legacy baseline:
        //    No DiscoveryContext, no version probe cache, outer K-key rediscovery loop on miss.
        let legacy_start = Instant::now();
        let mut legacy_statuses = Vec::with_capacity(CLIENTS.len());
        for &client in CLIENTS {
            let exe = mock_exe(client);
            clear_version_cache_for(&home);
            let (mut status, _) = inspect_agent_config_and_executable(
                client,
                &home,
                port,
                keys[0],
                exe.as_deref(),
                None,
            );
            if !status.configured {
                for &fallback in &keys[1..] {
                    clear_version_cache_for(&home);
                    let (alt, _) = inspect_agent_config_and_executable(
                        client,
                        &home,
                        port,
                        fallback,
                        exe.as_deref(),
                        None,
                    );
                    if alt.configured {
                        status = alt;
                        break;
                    }
                }
            }
            legacy_statuses.push(status);
        }
        let legacy_elapsed = legacy_start.elapsed();

        // 2) Optimized cold pass: single DiscoveryContext + single-pass K-key in-memory inspect.
        clear_version_cache_for(&home);
        let cold_start = Instant::now();
        let cold_statuses = with_discovery_context(DiscoveryContext::new(home.clone()), || {
            CLIENTS
                .iter()
                .map(|&client| {
                    let exe = mock_exe(client);
                    inspect_agent_config_and_executable_for_keys(
                        client,
                        &home,
                        port,
                        keys[0],
                        &keys,
                        exe.as_deref(),
                        None,
                    )
                    .0
                })
                .collect::<Vec<_>>()
        });
        let cold_elapsed = cold_start.elapsed();

        // 3) Optimized warm steady-state refresh (metadata-keyed GLOBAL_VERSION_PROBE_CACHE warm).
        const WARM_ITERS: u32 = 5;
        let warm_start = Instant::now();
        let mut warm_statuses = Vec::new();
        for _ in 0..WARM_ITERS {
            warm_statuses = with_discovery_context(DiscoveryContext::new(home.clone()), || {
                CLIENTS
                    .iter()
                    .map(|&client| {
                        let exe = mock_exe(client);
                        inspect_agent_config_and_executable_for_keys(
                            client,
                            &home,
                            port,
                            keys[0],
                            &keys,
                            exe.as_deref(),
                            None,
                        )
                        .0
                    })
                    .collect::<Vec<_>>()
            });
        }
        let warm_elapsed = warm_start.elapsed() / WARM_ITERS;

        let legacy_snap = snapshot(&legacy_statuses);
        assert_eq!(legacy_snap, snapshot(&cold_statuses));
        assert_eq!(legacy_snap, snapshot(&warm_statuses));

        let matched_count = warm_statuses
            .iter()
            .filter(|s| s.configured && s.current_api_key.as_deref() == Some(active_key))
            .count();
        assert!(
            matched_count >= 4,
            "Expected >=4 configured agents matched on 5th key, got {matched_count}"
        );

        let cold_speedup = legacy_elapsed.as_secs_f64() / cold_elapsed.as_secs_f64().max(1e-9);
        let warm_speedup = legacy_elapsed.as_secs_f64() / warm_elapsed.as_secs_f64().max(1e-9);
        eprintln!(
            "[bench] Agent discovery ({} agents, K={} keys, {} configured): legacy={legacy_elapsed:?}, cold={cold_elapsed:?} ({cold_speedup:.1}x), warm={warm_elapsed:?} ({warm_speedup:.1}x)",
            CLIENTS.len(),
            keys.len(),
            matched_count,
        );

        clear_version_cache_for(&home);
        assert!(
            cold_speedup > 2.0,
            "Expected >2x cold single-pass discovery speedup, got {cold_speedup:.1}x"
        );
        assert!(
            warm_speedup > 10.0,
            "Expected >10x warm cached discovery speedup, got {warm_speedup:.1}x"
        );
    }
}
