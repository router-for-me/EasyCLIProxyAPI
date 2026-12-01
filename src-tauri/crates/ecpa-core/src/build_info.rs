use std::sync::OnceLock;

#[derive(Clone, Copy, Debug)]
pub struct AppBuildInfo {
    pub app_version: &'static str,
    pub release_family: Option<&'static str>,
    pub stable_series_version: Option<&'static str>,
    pub preview_series_version: Option<&'static str>,
    pub gitcode_gui_repository: Option<&'static str>,
    pub gitcode_core_repository: Option<&'static str>,
}

const DEFAULT_BUILD_INFO: AppBuildInfo = AppBuildInfo {
    app_version: env!("CARGO_PKG_VERSION"),
    release_family: None,
    stable_series_version: None,
    preview_series_version: None,
    gitcode_gui_repository: None,
    gitcode_core_repository: None,
};

static BUILD_INFO: OnceLock<AppBuildInfo> = OnceLock::new();
static APP_USER_AGENT_VALUE: OnceLock<String> = OnceLock::new();
static CPA_USER_AGENT_VALUE: OnceLock<String> = OnceLock::new();

/// Registers build-time metadata captured by the top-level binary shell
/// (`cpa-gui` or `ecpa-web`) so internal workspace library crates keep a
/// stable compilation fingerprint across version bumps and release env changes.
pub fn init_build_info(info: AppBuildInfo) {
    let _ = BUILD_INFO.set(info);
}

pub fn build_info() -> AppBuildInfo {
    *BUILD_INFO.get().unwrap_or(&DEFAULT_BUILD_INFO)
}

pub fn app_version() -> &'static str {
    build_info().app_version
}

pub fn app_user_agent() -> &'static str {
    APP_USER_AGENT_VALUE
        .get_or_init(|| {
            format!(
                "EasyCLIProxyAPI/{} (+https://github.com/router-for-me/EasyCLIProxyAPI)",
                app_version()
            )
        })
        .as_str()
}

pub(crate) fn cpa_user_agent() -> &'static str {
    CPA_USER_AGENT_VALUE
        .get_or_init(|| {
            format!(
                "CPA-GUI/{} (+https://github.com/router-for-me/CLIProxyAPI)",
                app_version()
            )
        })
        .as_str()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_build_info_exposes_fixed_internal_version_and_user_agents() {
        assert_eq!(app_version(), env!("CARGO_PKG_VERSION"));
        assert!(app_user_agent().starts_with("EasyCLIProxyAPI/"));
        assert!(cpa_user_agent().starts_with("CPA-GUI/"));
    }
}
