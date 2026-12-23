//! Unified JSON-RPC command dispatcher shared by the desktop Tauri shell
//! (`cpa-gui`) and the headless WebUI server (`ecpa-web`).

use ecpa_core::runtime::{AppHandle, RpcFuture, RpcResult};
use serde_json::Value;

type RpcHandler = fn(AppHandle, Value) -> RpcFuture;

/// Returns whether a command name is handled by the shared RPC layer.
pub fn is_known_command(command: &str) -> bool {
    lookup_local(command).is_some() || lookup_remote(command).is_some()
}

/// Dispatches a command respecting the active local vs. external remote CPA mode.
pub async fn dispatch(app: AppHandle, command: &str, args: Value) -> RpcResult {
    let remote = app
        .try_state::<ecpa_core::remote_cpa::RemoteCpaState>()
        .is_some_and(|state| state.uses_external_dispatch());
    let handler = if remote {
        match lookup_remote(command) {
            Some(handler) => handler,
            None if lookup_local(command).is_some() => {
                return Err(Value::String(format!(
                    "Built-in CPA operation unavailable for the selected external instance: {command}"
                )));
            }
            None => return Err(Value::String(format!("Unknown command: {command}"))),
        }
    } else {
        lookup_local(command)
            .ok_or_else(|| Value::String(format!("Unknown command: {command}")))?
    };
    handler(app, args).await
}

ecpa_core::runtime::rpc_routes! {
    shared {
        ecpa_core::runtime => [get_runtime_capabilities],
        ecpa_core::filesystem => [browse_server_path],
        ecpa_usage::usage => [
            get_usage_collector_status, get_usage_overview, get_usage_analysis, get_usage_events,
            save_usage_events_export, get_usage_pricing, get_usage_storage_settings,
            repair_usage_cache_records, save_usage_storage_settings, shrink_usage_database,
            save_usage_model_price, delete_usage_model_price, delete_usage_manual_prices, preview_usage_model_prices,
            apply_usage_model_prices,
        ],
        ecpa_ranking => [
            get_ranking_status, get_ranking_leaderboard, get_ranking_avatar, get_ranking_preview,
            update_ranking_settings, start_ranking_registration, complete_ranking_registration,
            cancel_ranking_pending_registration, sync_ranking_now, withdraw_ranking, reset_ranking_local,
        ],
        ecpa_agent_usage => [
            get_agent_usage, sync_agent_usage, get_agent_usage_storage, clear_agent_usage_history,
        ],
        ecpa_core::remote_cpa => [
            get_cpa_connection, test_remote_cpa, select_cpa_connection, forget_cpa_instance,
        ],
        ecpa_core::remote_cpa::config_document => [read_cpa_config_document, save_cpa_config_document],
        ecpa_agents::commands => [
            get_thinking_aliases, get_model_alias_sources, get_thinking_alias_sources, get_speed_aliases,
            get_speed_alias_sources, create_thinking_alias, create_speed_alias,
            get_model_alias_edit_source, delete_thinking_alias, delete_speed_alias, get_agent_models,
            get_agent_config_statuses, refresh_agent_config_statuses, apply_agent_config,
            update_agent_config, set_agent_config_enabled, check_codex_oauth_login,
            check_pi_provider_update, install_pi_provider, update_pi_provider, repair_pi_provider,
            uninstall_pi_provider,
        ],
        ecpa_agents::templates => [preview_agent_config_template, apply_agent_config_template],
        ecpa_agent_launch::environments => [get_agent_environment_options],
        ecpa_agent_launch::launch => [
            get_deepseek_harness_process_status, launch_agent, restart_agent_app, restart_opencode_app,
            restart_codex_app, get_codex_cli_daemon_running, restart_codex_cli_daemon,
            stop_deepseek_harness_process, restart_deepseek_harness_process,
        ],
        ecpa_tools::mcp_servers => [
            list_mcp_servers, save_mcp_server, delete_mcp_server, set_mcp_server_enabled,
            sync_mcp_server_to_openclaw, import_mcp_servers_json, export_mcp_servers_json,
            open_mcp_skills_directory,
        ],
        ecpa_tools::agent_skills => [list_skills, get_skill_detail, set_skill_enabled],
        ecpa_antigravity => [
            antigravity_bridge_get_status, antigravity_bridge_save_settings,
            antigravity_bridge_discover_models, antigravity_bridge_add_models,
            antigravity_bridge_update_model, antigravity_bridge_remove_model,
            antigravity_bridge_test_model, antigravity_bridge_download_electron,
            antigravity_bridge_build_copy, antigravity_bridge_remove_copy,
            antigravity_bridge_launch_copy, antigravity_bridge_open_directory,
            antigravity_bridge_merge_history_to_original, antigravity_bridge_get_diagnostics,
        ],
        ecpa_updater::app_update => [
            check_app_update, get_app_update_task, get_version_source_settings, open_external_url,
        ],
        ecpa_core::sensitive_words => [fetch_latest_sensitive_word_rules],
        ecpa_tools::desktop_theme => [
            list_custom_themes, get_theme_selection, save_theme_selection, get_linux_system_theme,
        ],
        ecpa_agents::native_oauth => [get_codex_subagent_config, save_codex_subagent_config],
        ecpa_agents::zcode => [get_zcode_subagent_config, save_zcode_subagent_config],
        ecpa_agents::backups::restore => [restore_agent_config_backup, preview_agent_config_backup],
        ecpa_agents::backups => [
            delete_agent_config_backup, create_agent_config_backup, list_agent_config_backups,
        ],
        ecpa_core::app_settings => [
            get_gui_settings, get_software_settings, save_software_settings, get_usage_view_preferences,
            save_usage_view_preferences, detect_core_platform,
        ],
        ecpa_core::privacy_mode => [get_privacy_mode, save_privacy_mode],
        ecpa_core::oauth_browser => [list_oauth_browsers, open_oauth_url],
        ecpa_core::management_api => [
            import_vertex_credential, start_oauth_login, get_oauth_status, submit_oauth_callback,
            management_request, upload_auth_file, prepare_management_request, cancel_management_request,
        ],
        ecpa_provider_health::provider_health => [get_core_models, core_health_probe, cancel_health_probes],
        ecpa_core::plugins => [get_plugin_support],
        ecpa_account_switch => [
            account_switch_get_catalog, account_switch_list_accounts, account_switch_inspect_platform,
            account_switch_import_local, account_switch_preview_cpa_oauth,
            account_switch_import_cpa_oauth, account_switch_import_json, account_switch_export_json,
            account_switch_oauth_start, account_switch_oauth_poll, account_switch_oauth_cancel,
            account_switch_decouple_proxy, account_switch_switch_account, account_switch_refresh_quota,
            account_switch_update_account_meta, account_switch_delete_accounts,
            account_switch_manage_groups, account_switch_restart_client,
        ],
    }
    remote_only {
        ecpa_core::remote_cpa => [get_remote_cpa_keys, save_remote_cpa_keys, remote_core_settings],
    }
    local_only {
        ecpa_acp => [
            get_acp_status, acp_connect, switch_acp_account, add_acp_account,
            submit_acp_account_authorization, relogin_acp_account, rename_acp_account,
            update_acp_account_settings, update_acp_pool_settings, verify_acp_account,
            verify_all_acp_accounts, reset_acp_account_cooldown, remove_acp_account, logout_acp_account,
            cancel_acp_operation, select_acp_model, test_acp_connection, set_acp_upstream_enabled,
        ],
        ecpa_tools::desktop_theme => [open_custom_themes_directory, import_custom_theme],
        ecpa_core::app_settings => [
            health_check, get_core_status, resolve_api_access_remarks, save_api_access_remark,
            set_app_locale,
        ],
        ecpa_agents::commands => [
            update_codex_model_catalog, refresh_managed_codex_model_catalog,
            get_codex_model_catalog_editor, save_codex_model_catalog_editor, clear_codex_config,
        ],
        ecpa_agents::deepseek_harness => [
            get_deepseek_harness_model_catalog_editor, save_deepseek_harness_model_catalog_editor,
        ],
        ecpa_agents::zcode => [get_zcode_model_catalog_editor, save_zcode_model_catalog_editor],
        ecpa_agents::native_oauth => [
            restore_codex_official_config, set_codex_openai_provider, set_codex_remote_compaction,
            close_codex_config_modification,
        ],
        ecpa_agent_prompts::system_prompts => [
            get_agent_system_prompt_editor, save_agent_system_prompt_editor,
        ],
        ecpa_core::core_config::commands => [
            get_lan_ipv4, save_gui_settings, save_network_routing_settings,
            save_network_endpoint_settings, save_retry_settings, save_session_routing_settings,
            get_core_tls_settings, save_core_tls_settings, get_core_sensitive_words_settings,
            save_core_sensitive_words_settings, get_core_config_settings, save_core_logging_settings,
            set_core_request_log, add_core_api_key, update_core_api_key, delete_core_api_key,
            get_core_management_secret_key, set_core_management_secret_key,
            clear_core_management_secret_key, set_core_plugins_enabled, set_core_routing_strategy,
            set_core_proxy_url, set_core_session_affinity, set_core_session_affinity_ttl,
        ],
        ecpa_core::core_config::extended => [get_extended_core_config, save_extended_core_config],
        ecpa_core::plugins => [resolve_plugin_entry_path, get_plugin_latest_releases],
        ecpa_core::plugins::local_install => [install_local_plugin],
        ecpa_provider_health::provider_health => [provider_health_probe],
        ecpa_core::management_api => [open_auth_files_directory, open_core_logs_directory, open_core_config_directory],
        ecpa_updater::app_update => [
            set_download_source, add_custom_download_mirror, remove_custom_download_mirror,
            set_prefer_gitcode_downloads, start_app_update, cancel_app_update,
        ],
        ecpa_updater::auto_update => [
            get_auto_update_status, set_auto_update_settings, retry_auto_update,
        ],
        ecpa_core::core_runtime => [
            check_latest_core, list_core_versions, detect_bundled_core, install_core_version,
            install_bundled_core, cancel_core_install, get_core_install_task, start_core_process,
            stop_core_process, restart_core_process,
        ],
        ecpa_codex_sessions => [
            list_codex_sessions, delete_codex_sessions, get_codex_history_status, repair_codex_session_metadata,
            preview_codex_session_index_cleanup, apply_codex_session_index_cleanup,
        ],
        ecpa_codex_sessions::context => [
            get_codex_session_context, save_codex_session_context, open_codex_session_rollout,
        ],
        ecpa_reverse_proxy::reverse_proxy => [
            reverse_proxy_get_state, reverse_proxy_apply, reverse_proxy_start, reverse_proxy_stop,
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_and_local_routes_cover_known_commands() {
        assert!(is_known_command("get_runtime_capabilities"));
        assert!(lookup_remote("get_remote_cpa_keys").is_some());
        assert!(lookup_local("get_remote_cpa_keys").is_none());
        assert!(lookup_local("start_core_process").is_some());
        assert!(lookup_remote("start_core_process").is_none());
        for pi_cmd in [
            "check_pi_provider_update",
            "install_pi_provider",
            "update_pi_provider",
            "repair_pi_provider",
            "uninstall_pi_provider",
        ] {
            assert!(lookup_local(pi_cmd).is_some(), "missing local route: {pi_cmd}");
            assert!(lookup_remote(pi_cmd).is_some(), "missing remote route: {pi_cmd}");
        }
        assert!(!is_known_command("__nonexistent_command__"));
    }
}
