use super::*;

mod codex_cli;

mod support {
    use super::*;

    pub(super) fn agent_test_home(name: &str) -> PathBuf {
        let path = ecpa_core::unique_test_temp_path(&format!("cpa-gui-agent-{name}"));
        fs::create_dir_all(&path).unwrap();
        path
    }
}
