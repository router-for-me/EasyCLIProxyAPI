use std::sync::Arc;

pub mod reverse_proxy;

pub use reverse_proxy::{
    connection_header_tokens, harden_core_config_document, has_connection_token,
    is_hop_by_hop_name, load_tls_server_config, ReverseProxyConfig, ReverseProxyManagerState,
};

struct CoreReverseProxyHooks;

impl ecpa_core::runtime::ReverseProxyHooks for CoreReverseProxyHooks {
    fn active_listener(&self, app: &ecpa_core::AppHandle) -> Option<std::net::SocketAddr> {
        let state = app.try_state::<ReverseProxyManagerState>()?.get_state().ok()?;
        state.listening.filter(|_| state.running)?.parse().ok()
    }

    fn restore(&self, app: ecpa_core::AppHandle) {
        ecpa_core::runtime::async_runtime::spawn(async move {
            let manager = app.state::<ReverseProxyManagerState>();
            if let Err(error) = manager.restore(app.clone()).await {
                eprintln!("Failed to restore reverse proxy listener: {error}");
            }
        });
    }

    fn restore_after_core_start(
        &self,
        app: ecpa_core::AppHandle,
    ) -> ecpa_core::runtime::ReverseProxyFuture {
        Box::pin(async move {
            let Some(manager) = app.try_state::<ReverseProxyManagerState>() else {
                return Ok(());
            };
            manager
                .restore_after_core_start(&app, app.state::<ecpa_core::CoreProcessState>().inner())
                .await
                .map(|_| ())
        })
    }
}

/// Registers reverse proxy manager state and lifecycle hooks with `app`.
pub fn register_lifecycle_hooks(app: &ecpa_core::AppHandle) {
    if app.try_state::<ReverseProxyManagerState>().is_none() {
        app.manage(ReverseProxyManagerState::default());
    }
    app.manage(ecpa_core::runtime::RegisteredReverseProxyHooks(Arc::new(
        CoreReverseProxyHooks,
    )));
}
