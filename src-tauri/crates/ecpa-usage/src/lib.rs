pub mod usage;

pub use usage::*;

use ecpa_core::{
    app_settings,
    core_config::usage_provider_section,
    core_runtime::{apply_configured_proxy, core_base_dir, current_core_status},
    management_api::{
        format_management_request_error, management_authorization, management_endpoint,
        management_http_client,
    },
    model_capabilities::{CapabilitiesEnsureFuture, ModelCapabilitiesProvider},
    remote_cpa, runtime, ApiAccessRemarkLocator, ApiAccessRemarkQuery, CoreProcessState,
    GuiConfigFile, GuiConfigState,
};
#[cfg(target_os = "macos")]
use ecpa_core::core_runtime::executable_dir;
#[cfg(test)]
use ecpa_core::{
    agent_shared::sha256_bytes, core_config::api_access_key_hash, AutoUpdateSettings,
    GuiApiAccessRemark, GuiApiKeyEntry, VersionDownloadSource, WindowsCloseBehavior,
    DEFAULT_AGENT_TERMINAL, DEFAULT_DISABLE_COOLING, DEFAULT_ERROR_LOGS_MAX_FILES,
    DEFAULT_LOGS_MAX_TOTAL_SIZE_MB, DEFAULT_MAX_RETRY_CREDENTIALS, DEFAULT_MAX_RETRY_INTERVAL,
    DEFAULT_REDIS_USAGE_QUEUE_RETENTION_SECONDS, DEFAULT_REQUEST_RETRY,
    DEFAULT_STREAMING_BOOTSTRAP_RETRIES, DEFAULT_TRANSIENT_ERROR_COOLDOWN_SECONDS,
};
use std::sync::Arc;

struct UsageLifecycleHooks;

impl runtime::UsageHooks for UsageLifecycleHooks {
    fn persist_local_usage_event(
        &self,
        app: &runtime::AppHandle,
        source: &str,
        event: serde_json::Value,
    ) -> Result<(), String> {
        usage::persist_local_usage_event(app, source, event).map(|_| ())
    }

    fn switch_collector(&self, app: &runtime::AppHandle) {
        usage::switch_collector(app);
    }

    fn start_collector(&self, app: runtime::AppHandle) {
        usage::start_usage_collector(app);
    }

    fn stop_collector(&self, app: &runtime::AppHandle) {
        usage::stop_usage_collector(app);
    }
}

struct UsageCapabilitiesProvider;

impl ModelCapabilitiesProvider for UsageCapabilitiesProvider {
    fn load_snapshot(&self) -> Vec<ModelCapabilities> {
        usage::load_model_capabilities_snapshot()
    }

    fn ensure_catalog(&self) -> CapabilitiesEnsureFuture {
        Box::pin(async { usage::ensure_model_capabilities_catalog().await })
    }
}

pub fn register_lifecycle_hooks(app: &runtime::AppHandle) {
    ecpa_core::model_capabilities::register_model_capabilities_provider(Arc::new(
        UsageCapabilitiesProvider,
    ));
    app.manage(runtime::RegisteredUsageHooks(Arc::new(
        UsageLifecycleHooks,
    )));
}
