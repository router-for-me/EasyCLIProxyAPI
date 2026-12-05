#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::Arc;

fn build_context() -> tauri::Context<tauri::Wry> {
    tauri::generate_context!()
}

fn main() {
    ecpa_desktop::run(
        ecpa_core::AppBuildInfo {
            app_version: env!("CARGO_PKG_VERSION"),
            release_family: option_env!("ECPA_RELEASE_FAMILY"),
            stable_series_version: option_env!("ECPA_STABLE_SERIES_VERSION"),
            preview_series_version: option_env!("ECPA_PREVIEW_SERIES_VERSION"),
            gitcode_gui_repository: option_env!("GITCODE_GUI_REPOSITORY"),
            gitcode_core_repository: option_env!("GITCODE_CORE_REPOSITORY"),
        },
        Arc::new(ecpa_app::AppFacade),
        build_context,
    );
}
