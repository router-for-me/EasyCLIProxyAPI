use super::types::SwitchPlatformId;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use sysinfo::{Pid, ProcessesToUpdate, System};

pub(crate) fn matches_platform_process(platform: SwitchPlatformId, name: &str, exe: Option<&Path>) -> bool {
    let lower_name = name.to_ascii_lowercase();
    if lower_name.contains("easycliproxyapi") || lower_name.contains("cpa-gui") { return false; }
    let lower_exe = || exe.map(|p| p.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    match platform {
        SwitchPlatformId::Codex => matches!(lower_name.as_str(), "codex.exe" | "codex" | "codex-desktop")
            || (matches!(lower_name.as_str(), "chatgpt.exe" | "chatgpt") && {
                let e = lower_exe();
                e.is_empty() || e.contains("openai") || e.contains("chatgpt") || e.contains("codex")
            }),
        SwitchPlatformId::Antigravity => matches!(lower_name.as_str(), "antigravity.exe" | "antigravity")
            || (!lower_name.contains("helper") && lower_exe().contains("antigravity")),
        SwitchPlatformId::GithubCopilot => matches!(lower_name.as_str(), "code.exe" | "code")
            || { let e = lower_exe(); e.ends_with("/electron") && e.contains("visual studio code") },
        SwitchPlatformId::WindsurfDevin => matches!(lower_name.as_str(), "windsurf.exe" | "windsurf" | "devin.exe" | "devin"),
        SwitchPlatformId::Workbuddy => matches!(lower_name.as_str(), "workbuddy.exe" | "workbuddy") && {
            let e = lower_exe(); !e.contains("workbuddy ai") && !e.contains("workbuddy-ai")
        },
        SwitchPlatformId::WorkbuddyAi => lower_name.contains("workbuddy") && {
            let e = lower_exe(); e.contains("workbuddy ai") || e.contains("workbuddy-ai")
        },
        SwitchPlatformId::Zcode => matches!(lower_name.as_str(), "zcode.exe" | "zcode"),
        SwitchPlatformId::ClaudeDesktop => matches!(lower_name.as_str(), "claude.exe" | "claude" | "claude-desktop" | "claude-desktop-native")
            && !lower_exe().contains("claude-code"),
        SwitchPlatformId::ClaudeCode | SwitchPlatformId::Grok | SwitchPlatformId::Kimi => false,
    }
}

pub(crate) fn detect_all_running_pids() -> HashMap<SwitchPlatformId, Vec<u32>> {
    let mut system = System::new();
    system.refresh_processes(ProcessesToUpdate::All, true);
    let mut result: HashMap<SwitchPlatformId, Vec<u32>> = HashMap::new();
    for (pid, process) in system.processes() {
        let name = process.name().to_string_lossy();
        let exe = process.exe();
        for p in SwitchPlatformId::ALL {
            if p.supports_client_restart() && matches_platform_process(p, &name, exe) {
                result.entry(p).or_default().push(pid.as_u32());
            }
        }
    }
    for pids in result.values_mut() { pids.sort_unstable(); pids.dedup(); }
    result
}

pub(crate) fn detect_running_pids(platform: SwitchPlatformId) -> Vec<u32> {
    if !platform.supports_client_restart() { return Vec::new(); }
    let mut system = System::new();
    system.refresh_processes(ProcessesToUpdate::All, true);
    let mut pids: Vec<u32> = system.processes().iter()
        .filter(|(_, p)| matches_platform_process(platform, &p.name().to_string_lossy(), p.exe()))
        .map(|(pid, _)| pid.as_u32()).collect();
    pids.sort_unstable();
    pids.dedup();
    pids
}

fn stop_and_capture_processes(platform: SwitchPlatformId) -> (bool, Option<PathBuf>, usize) {
    if !platform.supports_client_restart() { return (false, None, 0); }
    let mut system = System::new();
    system.refresh_processes(ProcessesToUpdate::All, true);
    let (mut matched_pids, mut captured_exe, mut stopped) = (Vec::<Pid>::new(), None, 0usize);
    for (&pid, proc_) in system.processes() {
        if matches_platform_process(platform, &proc_.name().to_string_lossy(), proc_.exe()) {
            matched_pids.push(pid);
            if captured_exe.is_none() {
                captured_exe = proc_.exe().filter(|p| p.is_file()).map(Path::to_path_buf);
            }
            if proc_.kill() { stopped += 1; }
        }
    }
    let was_running = !matched_pids.is_empty();
    if stopped > 0 {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            system.refresh_processes(ProcessesToUpdate::Some(&matched_pids), true);
            matched_pids.retain(|pid| system.process(*pid).is_some());
            if matched_pids.is_empty() { break; }
            std::thread::sleep(Duration::from_millis(120));
        }
    }
    (was_running, captured_exe, stopped)
}

pub(crate) fn stop_client_processes(platform: SwitchPlatformId) -> Result<usize, String> {
    Ok(stop_and_capture_processes(platform).2)
}

pub(crate) fn restart_platform_client(app: &ecpa_core::runtime::AppHandle, platform: SwitchPlatformId) -> Result<bool, String> {
    let home = app.path().home_dir().map_err(|e| format!("Failed to resolve user home directory: {e}"))?;
    let (was_running, captured_exe, _) = stop_and_capture_processes(platform);
    let Some(exe) = captured_exe.or_else(|| find_default_desktop_executable(platform, &home)) else {
        return Ok(was_running);
    };
    #[cfg(target_os = "macos")]
    if let Some(bundle) = exe.ancestors().find(|p| p.extension().and_then(|v| v.to_str()) == Some("app")) {
        std::process::Command::new("open").arg("-a").arg(bundle).spawn()
            .map_err(|e| format!("Failed to launch {}: {e}", bundle.display()))?;
        return Ok(true);
    }
    let mut cmd = std::process::Command::new(&exe);
    ecpa_core::runtime::agent_bridge::sanitize_host_command_environment(&mut cmd);
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; cmd.creation_flags(0x00000008); }
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
        .spawn().map_err(|e| format!("Failed to restart {}: {e}", exe.display()))?;
    Ok(true)
}

fn find_default_desktop_executable(platform: SwitchPlatformId, home: &Path) -> Option<PathBuf> {
    use ecpa_core::runtime::agent_bridge as b;
    match platform {
        SwitchPlatformId::Codex => b::find_codex_desktop_executable(home),
        SwitchPlatformId::Workbuddy | SwitchPlatformId::WorkbuddyAi => b::find_workbuddy_desktop_executable(home),
        SwitchPlatformId::Zcode => b::find_zcode_desktop_executable(home),
        SwitchPlatformId::GithubCopilot => b::find_agent_executable(ecpa_core::AgentClient::VscodeCopilot, home),
        SwitchPlatformId::ClaudeDesktop => b::find_agent_executable(ecpa_core::AgentClient::ClaudeDesktop, home),
        #[cfg(target_os = "windows")]
        SwitchPlatformId::WindsurfDevin => {
            let la = std::env::var_os("LOCALAPPDATA").map(PathBuf::from)?;
            [la.join("Programs/Devin/Devin.exe"), la.join("Programs/Windsurf/Windsurf.exe")].into_iter().find(|p| p.is_file())
        }
        #[cfg(target_os = "windows")]
        SwitchPlatformId::Antigravity => {
            let p = std::env::var_os("LOCALAPPDATA").map(PathBuf::from)?.join("Programs/Antigravity/Antigravity.exe");
            p.is_file().then_some(p)
        }
        #[cfg(target_os = "macos")]
        SwitchPlatformId::WindsurfDevin => ["/Applications/Devin.app", "/Applications/Windsurf.app"].into_iter().map(PathBuf::from).find(|p| p.exists()),
        #[cfg(target_os = "macos")]
        SwitchPlatformId::Antigravity => Some(PathBuf::from("/Applications/Antigravity.app")).filter(|p| p.exists()),
        #[cfg(target_os = "linux")]
        SwitchPlatformId::WindsurfDevin => super::adapters::windsurf_devin::find_linux_windsurf_devin_executable(home),
        #[cfg(target_os = "linux")]
        SwitchPlatformId::Antigravity => super::adapters::antigravity::find_linux_antigravity_desktop_executable(home),
        _ => None,
    }
}
