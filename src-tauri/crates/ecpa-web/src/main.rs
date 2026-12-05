use rust_embed::RustEmbed;
use std::{borrow::Cow, sync::Arc};

#[derive(RustEmbed)]
#[folder = "$ECPA_WEB_DIST_DIR"]
struct EmbeddedDist;

fn lookup_embedded_asset(path: &str) -> Option<Cow<'static, [u8]>> {
    EmbeddedDist::get(path).map(|file| file.data)
}

fn main() {
    ecpa_web_server::run(
        ecpa_core::AppBuildInfo {
            app_version: env!("CARGO_PKG_VERSION"),
            release_family: option_env!("ECPA_RELEASE_FAMILY"),
            stable_series_version: option_env!("ECPA_STABLE_SERIES_VERSION"),
            preview_series_version: option_env!("ECPA_PREVIEW_SERIES_VERSION"),
            gitcode_gui_repository: option_env!("GITCODE_GUI_REPOSITORY"),
            gitcode_core_repository: option_env!("GITCODE_CORE_REPOSITORY"),
        },
        Arc::new(ecpa_app::AppFacade),
        lookup_embedded_asset,
    );
}
