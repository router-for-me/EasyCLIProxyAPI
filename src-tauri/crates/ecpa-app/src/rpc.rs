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
            None => {
                return Err(Value::String(format!("Unknown command: {command}")));
            }
        }
    } else {
        match lookup_local(command) {
            Some(handler) => handler,
            None => {
                return Err(Value::String(format!("Unknown command: {command}")));
            }
        }
    };
    handler(app, args).await
}

macro_rules! define_rpc_routes {
    (
        shared { $($shared_cmd:literal => $shared_fn:path,)* }
        remote_only { $($remote_cmd:literal => $remote_fn:path,)* }
        local_only { $($local_cmd:literal => $local_fn:path,)* }
    ) => {
        fn lookup_remote(command: &str) -> Option<RpcHandler> {
            Some(match command {
                $($shared_cmd => $shared_fn,)*
                $($remote_cmd => $remote_fn,)*
                _ => return None,
            })
        }

        fn lookup_local(command: &str) -> Option<RpcHandler> {
            Some(match command {
                $($shared_cmd => $shared_fn,)*
                $($local_cmd => $local_fn,)*
                _ => return None,
            })
        }
    };
}

define_rpc_routes! {
    shared {
        "get_runtime_capabilities" => ecpa_core::runtime::__ecpa_rpc_get_runtime_capabilities,
        "browse_server_path" => ecpa_core::filesystem::__ecpa_rpc_browse_server_path,
        "get_usage_collector_status" => ecpa_usage::usage::__ecpa_rpc_get_usage_collector_status,
        "get_usage_overview" => ecpa_usage::usage::__ecpa_rpc_get_usage_overview,
        "get_usage_analysis" => ecpa_usage::usage::__ecpa_rpc_get_usage_analysis,
        "get_usage_events" => ecpa_usage::usage::__ecpa_rpc_get_usage_events,
        "save_usage_events_export" => ecpa_usage::usage::__ecpa_rpc_save_usage_events_export,
        "get_usage_pricing" => ecpa_usage::usage::__ecpa_rpc_get_usage_pricing,
        "get_usage_storage_settings" => ecpa_usage::usage::__ecpa_rpc_get_usage_storage_settings,
        "repair_usage_cache_records" => ecpa_usage::usage::__ecpa_rpc_repair_usage_cache_records,
        "save_usage_storage_settings" => ecpa_usage::usage::__ecpa_rpc_save_usage_storage_settings,
        "shrink_usage_database" => ecpa_usage::usage::__ecpa_rpc_shrink_usage_database,
        "save_usage_model_price" => ecpa_usage::usage::__ecpa_rpc_save_usage_model_price,
        "delete_usage_model_price" => ecpa_usage::usage::__ecpa_rpc_delete_usage_model_price,
        "preview_usage_model_prices" => ecpa_usage::usage::__ecpa_rpc_preview_usage_model_prices,
        "apply_usage_model_prices" => ecpa_usage::usage::__ecpa_rpc_apply_usage_model_prices,
        "get_ranking_status" => ecpa_ranking::__ecpa_rpc_get_ranking_status,
        "get_ranking_leaderboard" => ecpa_ranking::__ecpa_rpc_get_ranking_leaderboard,
        "get_ranking_avatar" => ecpa_ranking::__ecpa_rpc_get_ranking_avatar,
        "get_ranking_preview" => ecpa_ranking::__ecpa_rpc_get_ranking_preview,
        "update_ranking_settings" => ecpa_ranking::__ecpa_rpc_update_ranking_settings,
        "start_ranking_registration" => ecpa_ranking::__ecpa_rpc_start_ranking_registration,
        "complete_ranking_registration" => ecpa_ranking::__ecpa_rpc_complete_ranking_registration,
        "cancel_ranking_pending_registration" => ecpa_ranking::__ecpa_rpc_cancel_ranking_pending_registration,
        "sync_ranking_now" => ecpa_ranking::__ecpa_rpc_sync_ranking_now,
        "withdraw_ranking" => ecpa_ranking::__ecpa_rpc_withdraw_ranking,
        "reset_ranking_local" => ecpa_ranking::__ecpa_rpc_reset_ranking_local,
        "get_agent_usage" => ecpa_agent_usage::__ecpa_rpc_get_agent_usage,
        "sync_agent_usage" => ecpa_agent_usage::__ecpa_rpc_sync_agent_usage,
        "get_agent_usage_storage" => ecpa_agent_usage::__ecpa_rpc_get_agent_usage_storage,
        "clear_agent_usage_history" => ecpa_agent_usage::__ecpa_rpc_clear_agent_usage_history,
        "get_cpa_connection" => ecpa_core::remote_cpa::__ecpa_rpc_get_cpa_connection,
        "read_cpa_config_document" => ecpa_core::remote_cpa::config_document::__ecpa_rpc_read_cpa_config_document,
        "save_cpa_config_document" => ecpa_core::remote_cpa::config_document::__ecpa_rpc_save_cpa_config_document,
        "test_remote_cpa" => ecpa_core::remote_cpa::__ecpa_rpc_test_remote_cpa,
        "select_cpa_connection" => ecpa_core::remote_cpa::__ecpa_rpc_select_cpa_connection,
        "forget_cpa_instance" => ecpa_core::remote_cpa::__ecpa_rpc_forget_cpa_instance,
        "get_thinking_aliases" => ecpa_agents::commands::__ecpa_rpc_get_thinking_aliases,
        "get_model_alias_sources" => ecpa_agents::commands::__ecpa_rpc_get_model_alias_sources,
        "get_thinking_alias_sources" => ecpa_agents::commands::__ecpa_rpc_get_thinking_alias_sources,
        "get_speed_aliases" => ecpa_agents::commands::__ecpa_rpc_get_speed_aliases,
        "get_speed_alias_sources" => ecpa_agents::commands::__ecpa_rpc_get_speed_alias_sources,
        "create_thinking_alias" => ecpa_agents::commands::__ecpa_rpc_create_thinking_alias,
        "create_speed_alias" => ecpa_agents::commands::__ecpa_rpc_create_speed_alias,
        "get_model_alias_edit_source" => ecpa_agents::commands::__ecpa_rpc_get_model_alias_edit_source,
        "delete_thinking_alias" => ecpa_agents::commands::__ecpa_rpc_delete_thinking_alias,
        "delete_speed_alias" => ecpa_agents::commands::__ecpa_rpc_delete_speed_alias,
        "get_agent_models" => ecpa_agents::commands::__ecpa_rpc_get_agent_models,
        "get_agent_config_statuses" => ecpa_agents::commands::__ecpa_rpc_get_agent_config_statuses,
        "refresh_agent_config_statuses" => ecpa_agents::commands::__ecpa_rpc_refresh_agent_config_statuses,
        "apply_agent_config" => ecpa_agents::commands::__ecpa_rpc_apply_agent_config,
        "update_agent_config" => ecpa_agents::commands::__ecpa_rpc_update_agent_config,
        "set_agent_config_enabled" => ecpa_agents::commands::__ecpa_rpc_set_agent_config_enabled,
        "preview_agent_config_template" => ecpa_agents::templates::__ecpa_rpc_preview_agent_config_template,
        "apply_agent_config_template" => ecpa_agents::templates::__ecpa_rpc_apply_agent_config_template,
        "get_agent_environment_options" => ecpa_agent_launch::environments::__ecpa_rpc_get_agent_environment_options,
        "get_deepseek_harness_process_status" => ecpa_agent_launch::launch::__ecpa_rpc_get_deepseek_harness_process_status,
        "launch_agent" => ecpa_agent_launch::launch::__ecpa_rpc_launch_agent,
        "restart_agent_app" => ecpa_agent_launch::launch::__ecpa_rpc_restart_agent_app,
        "restart_opencode_app" => ecpa_agent_launch::launch::__ecpa_rpc_restart_opencode_app,
        "restart_codex_app" => ecpa_agent_launch::launch::__ecpa_rpc_restart_codex_app,
        "get_codex_cli_daemon_running" => ecpa_agent_launch::launch::__ecpa_rpc_get_codex_cli_daemon_running,
        "restart_codex_cli_daemon" => ecpa_agent_launch::launch::__ecpa_rpc_restart_codex_cli_daemon,
        "stop_deepseek_harness_process" => ecpa_agent_launch::launch::__ecpa_rpc_stop_deepseek_harness_process,
        "restart_deepseek_harness_process" => ecpa_agent_launch::launch::__ecpa_rpc_restart_deepseek_harness_process,
        "list_mcp_servers" => ecpa_tools::mcp_servers::__ecpa_rpc_list_mcp_servers,
        "save_mcp_server" => ecpa_tools::mcp_servers::__ecpa_rpc_save_mcp_server,
        "delete_mcp_server" => ecpa_tools::mcp_servers::__ecpa_rpc_delete_mcp_server,
        "set_mcp_server_enabled" => ecpa_tools::mcp_servers::__ecpa_rpc_set_mcp_server_enabled,
        "sync_mcp_server_to_openclaw" => ecpa_tools::mcp_servers::__ecpa_rpc_sync_mcp_server_to_openclaw,
        "import_mcp_servers_json" => ecpa_tools::mcp_servers::__ecpa_rpc_import_mcp_servers_json,
        "export_mcp_servers_json" => ecpa_tools::mcp_servers::__ecpa_rpc_export_mcp_servers_json,
        "open_mcp_skills_directory" => ecpa_tools::mcp_servers::__ecpa_rpc_open_mcp_skills_directory,
        "list_skills" => ecpa_tools::agent_skills::__ecpa_rpc_list_skills,
        "get_skill_detail" => ecpa_tools::agent_skills::__ecpa_rpc_get_skill_detail,
        "set_skill_enabled" => ecpa_tools::agent_skills::__ecpa_rpc_set_skill_enabled,
        "antigravity_bridge_get_status" => ecpa_antigravity::__ecpa_rpc_antigravity_bridge_get_status,
        "antigravity_bridge_save_settings" => ecpa_antigravity::__ecpa_rpc_antigravity_bridge_save_settings,
        "antigravity_bridge_discover_models" => ecpa_antigravity::__ecpa_rpc_antigravity_bridge_discover_models,
        "antigravity_bridge_add_models" => ecpa_antigravity::__ecpa_rpc_antigravity_bridge_add_models,
        "antigravity_bridge_update_model" => ecpa_antigravity::__ecpa_rpc_antigravity_bridge_update_model,
        "antigravity_bridge_remove_model" => ecpa_antigravity::__ecpa_rpc_antigravity_bridge_remove_model,
        "antigravity_bridge_test_model" => ecpa_antigravity::__ecpa_rpc_antigravity_bridge_test_model,
        "antigravity_bridge_download_electron" => ecpa_antigravity::__ecpa_rpc_antigravity_bridge_download_electron,
        "antigravity_bridge_build_copy" => ecpa_antigravity::__ecpa_rpc_antigravity_bridge_build_copy,
        "antigravity_bridge_remove_copy" => ecpa_antigravity::__ecpa_rpc_antigravity_bridge_remove_copy,
        "antigravity_bridge_launch_copy" => ecpa_antigravity::__ecpa_rpc_antigravity_bridge_launch_copy,
        "antigravity_bridge_open_directory" => ecpa_antigravity::__ecpa_rpc_antigravity_bridge_open_directory,
        "antigravity_bridge_merge_history_to_original" => ecpa_antigravity::__ecpa_rpc_antigravity_bridge_merge_history_to_original,
        "antigravity_bridge_get_diagnostics" => ecpa_antigravity::__ecpa_rpc_antigravity_bridge_get_diagnostics,
        "check_app_version_display" => ecpa_updater::app_update::__ecpa_rpc_check_app_version_display,
        "get_update_channel" => ecpa_updater::app_update::__ecpa_rpc_get_update_channel,
        "get_app_version_baselines" => ecpa_updater::app_update::__ecpa_rpc_get_app_version_baselines,
        "check_app_update" => ecpa_updater::app_update::__ecpa_rpc_check_app_update,
        "get_app_update_task" => ecpa_updater::app_update::__ecpa_rpc_get_app_update_task,
        "get_version_source_settings" => ecpa_updater::app_update::__ecpa_rpc_get_version_source_settings,
        "fetch_latest_sensitive_word_rules" => ecpa_core::sensitive_words::__ecpa_rpc_fetch_latest_sensitive_word_rules,
        "list_custom_themes" => ecpa_tools::desktop_theme::__ecpa_rpc_list_custom_themes,
        "get_theme_selection" => ecpa_tools::desktop_theme::__ecpa_rpc_get_theme_selection,
        "save_theme_selection" => ecpa_tools::desktop_theme::__ecpa_rpc_save_theme_selection,
        "get_linux_system_theme" => ecpa_tools::desktop_theme::__ecpa_rpc_get_linux_system_theme,
        "get_codex_subagent_config" => ecpa_agents::native_oauth::__ecpa_rpc_get_codex_subagent_config,
        "save_codex_subagent_config" => ecpa_agents::native_oauth::__ecpa_rpc_save_codex_subagent_config,
        "get_zcode_subagent_config" => ecpa_agents::zcode::__ecpa_rpc_get_zcode_subagent_config,
        "save_zcode_subagent_config" => ecpa_agents::zcode::__ecpa_rpc_save_zcode_subagent_config,
        "check_codex_oauth_login" => ecpa_agents::commands::__ecpa_rpc_check_codex_oauth_login,
        "restore_agent_config_backup" => ecpa_agents::backups::restore::__ecpa_rpc_restore_agent_config_backup,
        "delete_agent_config_backup" => ecpa_agents::backups::__ecpa_rpc_delete_agent_config_backup,
        "create_agent_config_backup" => ecpa_agents::backups::__ecpa_rpc_create_agent_config_backup,
        "list_agent_config_backups" => ecpa_agents::backups::__ecpa_rpc_list_agent_config_backups,
        "preview_agent_config_backup" => ecpa_agents::backups::restore::__ecpa_rpc_preview_agent_config_backup,
        "get_gui_settings" => ecpa_core::app_settings::__ecpa_rpc_get_gui_settings,
        "get_software_settings" => ecpa_core::app_settings::__ecpa_rpc_get_software_settings,
        "save_software_settings" => ecpa_core::app_settings::__ecpa_rpc_save_software_settings,
        "get_usage_view_preferences" => ecpa_core::app_settings::__ecpa_rpc_get_usage_view_preferences,
        "save_usage_view_preferences" => ecpa_core::app_settings::__ecpa_rpc_save_usage_view_preferences,
        "get_privacy_mode" => ecpa_core::privacy_mode::__ecpa_rpc_get_privacy_mode,
        "save_privacy_mode" => ecpa_core::privacy_mode::__ecpa_rpc_save_privacy_mode,
        "list_oauth_browsers" => ecpa_core::oauth_browser::__ecpa_rpc_list_oauth_browsers,
        "open_oauth_url" => ecpa_core::oauth_browser::__ecpa_rpc_open_oauth_url,
        "open_external_url" => ecpa_updater::app_update::__ecpa_rpc_open_external_url,
        "import_vertex_credential" => ecpa_core::management_api::__ecpa_rpc_import_vertex_credential,
        "start_oauth_login" => ecpa_core::management_api::__ecpa_rpc_start_oauth_login,
        "get_oauth_status" => ecpa_core::management_api::__ecpa_rpc_get_oauth_status,
        "submit_oauth_callback" => ecpa_core::management_api::__ecpa_rpc_submit_oauth_callback,
        "get_core_models" => ecpa_provider_health::provider_health::__ecpa_rpc_get_core_models,
        "core_health_probe" => ecpa_provider_health::provider_health::__ecpa_rpc_core_health_probe,
        "get_plugin_support" => ecpa_core::plugins::__ecpa_rpc_get_plugin_support,
        "management_request" => ecpa_core::management_api::__ecpa_rpc_management_request,
        "upload_auth_file" => ecpa_core::management_api::__ecpa_rpc_upload_auth_file,
        "prepare_management_request" => ecpa_core::management_api::__ecpa_rpc_prepare_management_request,
        "cancel_management_request" => ecpa_core::management_api::__ecpa_rpc_cancel_management_request,
        "detect_core_platform" => ecpa_core::app_settings::__ecpa_rpc_detect_core_platform,
        "account_switch_get_catalog" => ecpa_account_switch::__ecpa_rpc_account_switch_get_catalog,
        "account_switch_list_accounts" => ecpa_account_switch::__ecpa_rpc_account_switch_list_accounts,
        "account_switch_inspect_platform" => ecpa_account_switch::__ecpa_rpc_account_switch_inspect_platform,
        "account_switch_import_local" => ecpa_account_switch::__ecpa_rpc_account_switch_import_local,
        "account_switch_preview_cpa_oauth" => ecpa_account_switch::__ecpa_rpc_account_switch_preview_cpa_oauth,
        "account_switch_import_cpa_oauth" => ecpa_account_switch::__ecpa_rpc_account_switch_import_cpa_oauth,
        "account_switch_import_json" => ecpa_account_switch::__ecpa_rpc_account_switch_import_json,
        "account_switch_export_json" => ecpa_account_switch::__ecpa_rpc_account_switch_export_json,
        "account_switch_oauth_start" => ecpa_account_switch::__ecpa_rpc_account_switch_oauth_start,
        "account_switch_oauth_poll" => ecpa_account_switch::__ecpa_rpc_account_switch_oauth_poll,
        "account_switch_oauth_cancel" => ecpa_account_switch::__ecpa_rpc_account_switch_oauth_cancel,
        "account_switch_decouple_proxy" => ecpa_account_switch::__ecpa_rpc_account_switch_decouple_proxy,
        "account_switch_switch_account" => ecpa_account_switch::__ecpa_rpc_account_switch_switch_account,
        "account_switch_refresh_quota" => ecpa_account_switch::__ecpa_rpc_account_switch_refresh_quota,
        "account_switch_update_account_meta" => ecpa_account_switch::__ecpa_rpc_account_switch_update_account_meta,
        "account_switch_delete_accounts" => ecpa_account_switch::__ecpa_rpc_account_switch_delete_accounts,
        "account_switch_manage_groups" => ecpa_account_switch::__ecpa_rpc_account_switch_manage_groups,
        "account_switch_restart_client" => ecpa_account_switch::__ecpa_rpc_account_switch_restart_client,
    }
    remote_only {
        "get_remote_cpa_keys" => ecpa_core::remote_cpa::__ecpa_rpc_get_remote_cpa_keys,
        "save_remote_cpa_keys" => ecpa_core::remote_cpa::__ecpa_rpc_save_remote_cpa_keys,
        "remote_core_settings" => ecpa_core::remote_cpa::__ecpa_rpc_remote_core_settings,
    }
    local_only {
        "get_acp_status" => ecpa_acp::__ecpa_rpc_get_acp_status,
        "acp_connect" => ecpa_acp::__ecpa_rpc_acp_connect,
        "switch_acp_account" => ecpa_acp::__ecpa_rpc_switch_acp_account,
        "add_acp_account" => ecpa_acp::__ecpa_rpc_add_acp_account,
        "submit_acp_account_authorization" => ecpa_acp::__ecpa_rpc_submit_acp_account_authorization,
        "relogin_acp_account" => ecpa_acp::__ecpa_rpc_relogin_acp_account,
        "rename_acp_account" => ecpa_acp::__ecpa_rpc_rename_acp_account,
        "update_acp_account_settings" => ecpa_acp::__ecpa_rpc_update_acp_account_settings,
        "update_acp_pool_settings" => ecpa_acp::__ecpa_rpc_update_acp_pool_settings,
        "verify_acp_account" => ecpa_acp::__ecpa_rpc_verify_acp_account,
        "verify_all_acp_accounts" => ecpa_acp::__ecpa_rpc_verify_all_acp_accounts,
        "reset_acp_account_cooldown" => ecpa_acp::__ecpa_rpc_reset_acp_account_cooldown,
        "remove_acp_account" => ecpa_acp::__ecpa_rpc_remove_acp_account,
        "logout_acp_account" => ecpa_acp::__ecpa_rpc_logout_acp_account,
        "cancel_acp_operation" => ecpa_acp::__ecpa_rpc_cancel_acp_operation,
        "select_acp_model" => ecpa_acp::__ecpa_rpc_select_acp_model,
        "test_acp_connection" => ecpa_acp::__ecpa_rpc_test_acp_connection,
        "set_acp_upstream_enabled" => ecpa_acp::__ecpa_rpc_set_acp_upstream_enabled,
        "open_custom_themes_directory" => ecpa_tools::desktop_theme::__ecpa_rpc_open_custom_themes_directory,
        "import_custom_theme" => ecpa_tools::desktop_theme::__ecpa_rpc_import_custom_theme,
        "health_check" => ecpa_core::app_settings::__ecpa_rpc_health_check,
        "get_core_status" => ecpa_core::app_settings::__ecpa_rpc_get_core_status,
        "resolve_api_access_remarks" => ecpa_core::app_settings::__ecpa_rpc_resolve_api_access_remarks,
        "save_api_access_remark" => ecpa_core::app_settings::__ecpa_rpc_save_api_access_remark,
        "set_app_locale" => ecpa_core::app_settings::__ecpa_rpc_set_app_locale,
        "check_pi_provider_update" => ecpa_agents::commands::__ecpa_rpc_check_pi_provider_update,
        "install_pi_provider" => ecpa_agents::commands::__ecpa_rpc_install_pi_provider,
        "update_pi_provider" => ecpa_agents::commands::__ecpa_rpc_update_pi_provider,
        "repair_pi_provider" => ecpa_agents::commands::__ecpa_rpc_repair_pi_provider,
        "uninstall_pi_provider" => ecpa_agents::commands::__ecpa_rpc_uninstall_pi_provider,
        "update_codex_model_catalog" => ecpa_agents::commands::__ecpa_rpc_update_codex_model_catalog,
        "refresh_managed_codex_model_catalog" => ecpa_agents::commands::__ecpa_rpc_refresh_managed_codex_model_catalog,
        "get_deepseek_harness_model_catalog_editor" => ecpa_agents::deepseek_harness::__ecpa_rpc_get_deepseek_harness_model_catalog_editor,
        "save_deepseek_harness_model_catalog_editor" => ecpa_agents::deepseek_harness::__ecpa_rpc_save_deepseek_harness_model_catalog_editor,
        "get_codex_model_catalog_editor" => ecpa_agents::commands::__ecpa_rpc_get_codex_model_catalog_editor,
        "save_codex_model_catalog_editor" => ecpa_agents::commands::__ecpa_rpc_save_codex_model_catalog_editor,
        "get_zcode_model_catalog_editor" => ecpa_agents::zcode::__ecpa_rpc_get_zcode_model_catalog_editor,
        "save_zcode_model_catalog_editor" => ecpa_agents::zcode::__ecpa_rpc_save_zcode_model_catalog_editor,
        "clear_codex_config" => ecpa_agents::commands::__ecpa_rpc_clear_codex_config,
        "restore_codex_official_config" => ecpa_agents::native_oauth::__ecpa_rpc_restore_codex_official_config,
        "set_codex_openai_provider" => ecpa_agents::native_oauth::__ecpa_rpc_set_codex_openai_provider,
        "set_codex_remote_compaction" => ecpa_agents::native_oauth::__ecpa_rpc_set_codex_remote_compaction,
        "get_agent_system_prompt_editor" => ecpa_agent_prompts::system_prompts::__ecpa_rpc_get_agent_system_prompt_editor,
        "save_agent_system_prompt_editor" => ecpa_agent_prompts::system_prompts::__ecpa_rpc_save_agent_system_prompt_editor,
        "close_codex_config_modification" => ecpa_agents::native_oauth::__ecpa_rpc_close_codex_config_modification,
        "get_lan_ipv4" => ecpa_core::core_config::commands::__ecpa_rpc_get_lan_ipv4,
        "save_gui_settings" => ecpa_core::core_config::commands::__ecpa_rpc_save_gui_settings,
        "save_network_routing_settings" => ecpa_core::core_config::commands::__ecpa_rpc_save_network_routing_settings,
        "save_network_endpoint_settings" => ecpa_core::core_config::commands::__ecpa_rpc_save_network_endpoint_settings,
        "save_retry_settings" => ecpa_core::core_config::commands::__ecpa_rpc_save_retry_settings,
        "save_session_routing_settings" => ecpa_core::core_config::commands::__ecpa_rpc_save_session_routing_settings,
        "get_core_tls_settings" => ecpa_core::core_config::commands::__ecpa_rpc_get_core_tls_settings,
        "save_core_tls_settings" => ecpa_core::core_config::commands::__ecpa_rpc_save_core_tls_settings,
        "get_core_sensitive_words_settings" => ecpa_core::core_config::commands::__ecpa_rpc_get_core_sensitive_words_settings,
        "save_core_sensitive_words_settings" => ecpa_core::core_config::commands::__ecpa_rpc_save_core_sensitive_words_settings,
        "get_core_config_settings" => ecpa_core::core_config::commands::__ecpa_rpc_get_core_config_settings,
        "get_extended_core_config" => ecpa_core::core_config::extended::__ecpa_rpc_get_extended_core_config,
        "save_extended_core_config" => ecpa_core::core_config::extended::__ecpa_rpc_save_extended_core_config,
        "save_core_logging_settings" => ecpa_core::core_config::commands::__ecpa_rpc_save_core_logging_settings,
        "set_core_request_log" => ecpa_core::core_config::commands::__ecpa_rpc_set_core_request_log,
        "add_core_api_key" => ecpa_core::core_config::commands::__ecpa_rpc_add_core_api_key,
        "update_core_api_key" => ecpa_core::core_config::commands::__ecpa_rpc_update_core_api_key,
        "delete_core_api_key" => ecpa_core::core_config::commands::__ecpa_rpc_delete_core_api_key,
        "get_core_management_secret_key" => ecpa_core::core_config::commands::__ecpa_rpc_get_core_management_secret_key,
        "set_core_management_secret_key" => ecpa_core::core_config::commands::__ecpa_rpc_set_core_management_secret_key,
        "clear_core_management_secret_key" => ecpa_core::core_config::commands::__ecpa_rpc_clear_core_management_secret_key,
        "resolve_plugin_entry_path" => ecpa_core::plugins::__ecpa_rpc_resolve_plugin_entry_path,
        "install_local_plugin" => ecpa_core::plugins::local_install::__ecpa_rpc_install_local_plugin,
        "get_plugin_latest_releases" => ecpa_core::plugins::__ecpa_rpc_get_plugin_latest_releases,
        "provider_health_probe" => ecpa_provider_health::provider_health::__ecpa_rpc_provider_health_probe,
        "open_auth_files_directory" => ecpa_core::management_api::__ecpa_rpc_open_auth_files_directory,
        "open_core_logs_directory" => ecpa_core::management_api::__ecpa_rpc_open_core_logs_directory,
        "set_core_plugins_enabled" => ecpa_core::core_config::commands::__ecpa_rpc_set_core_plugins_enabled,
        "set_core_routing_strategy" => ecpa_core::core_config::commands::__ecpa_rpc_set_core_routing_strategy,
        "set_core_proxy_url" => ecpa_core::core_config::commands::__ecpa_rpc_set_core_proxy_url,
        "set_core_session_affinity" => ecpa_core::core_config::commands::__ecpa_rpc_set_core_session_affinity,
        "set_core_session_affinity_ttl" => ecpa_core::core_config::commands::__ecpa_rpc_set_core_session_affinity_ttl,
        "set_download_source" => ecpa_updater::app_update::__ecpa_rpc_set_download_source,
        "add_custom_download_mirror" => ecpa_updater::app_update::__ecpa_rpc_add_custom_download_mirror,
        "remove_custom_download_mirror" => ecpa_updater::app_update::__ecpa_rpc_remove_custom_download_mirror,
        "set_prefer_gitcode_downloads" => ecpa_updater::app_update::__ecpa_rpc_set_prefer_gitcode_downloads,
        "list_update_channels" => ecpa_updater::app_update::__ecpa_rpc_list_update_channels,
        "set_update_channel" => ecpa_updater::app_update::__ecpa_rpc_set_update_channel,
        "start_app_update" => ecpa_updater::app_update::__ecpa_rpc_start_app_update,
        "cancel_app_update" => ecpa_updater::app_update::__ecpa_rpc_cancel_app_update,
        "get_auto_update_status" => ecpa_updater::auto_update::__ecpa_rpc_get_auto_update_status,
        "set_auto_update_settings" => ecpa_updater::auto_update::__ecpa_rpc_set_auto_update_settings,
        "retry_auto_update" => ecpa_updater::auto_update::__ecpa_rpc_retry_auto_update,
        "check_latest_core" => ecpa_core::core_runtime::__ecpa_rpc_check_latest_core,
        "list_core_versions" => ecpa_core::core_runtime::__ecpa_rpc_list_core_versions,
        "detect_bundled_core" => ecpa_core::core_runtime::__ecpa_rpc_detect_bundled_core,
        "install_core_version" => ecpa_core::core_runtime::__ecpa_rpc_install_core_version,
        "install_bundled_core" => ecpa_core::core_runtime::__ecpa_rpc_install_bundled_core,
        "cancel_core_install" => ecpa_core::core_runtime::__ecpa_rpc_cancel_core_install,
        "get_core_install_task" => ecpa_core::core_runtime::__ecpa_rpc_get_core_install_task,
        "start_core_process" => ecpa_core::core_runtime::__ecpa_rpc_start_core_process,
        "stop_core_process" => ecpa_core::core_runtime::__ecpa_rpc_stop_core_process,
        "restart_core_process" => ecpa_core::core_runtime::__ecpa_rpc_restart_core_process,
        "list_codex_sessions" => ecpa_codex_sessions::__ecpa_rpc_list_codex_sessions,
        "delete_codex_sessions" => ecpa_codex_sessions::__ecpa_rpc_delete_codex_sessions,
        "repair_codex_session_metadata" => ecpa_codex_sessions::__ecpa_rpc_repair_codex_session_metadata,
        "preview_codex_session_index_cleanup" => ecpa_codex_sessions::__ecpa_rpc_preview_codex_session_index_cleanup,
        "apply_codex_session_index_cleanup" => ecpa_codex_sessions::__ecpa_rpc_apply_codex_session_index_cleanup,
        "get_codex_session_context" => ecpa_codex_sessions::context::__ecpa_rpc_get_codex_session_context,
        "save_codex_session_context" => ecpa_codex_sessions::context::__ecpa_rpc_save_codex_session_context,
        "open_codex_session_rollout" => ecpa_codex_sessions::context::__ecpa_rpc_open_codex_session_rollout,
        "reverse_proxy_get_state" => ecpa_reverse_proxy::reverse_proxy::__ecpa_rpc_reverse_proxy_get_state,
        "reverse_proxy_apply" => ecpa_reverse_proxy::reverse_proxy::__ecpa_rpc_reverse_proxy_apply,
        "reverse_proxy_start" => ecpa_reverse_proxy::reverse_proxy::__ecpa_rpc_reverse_proxy_start,
        "reverse_proxy_stop" => ecpa_reverse_proxy::reverse_proxy::__ecpa_rpc_reverse_proxy_stop,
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
        assert!(!is_known_command("__nonexistent_command__"));
    }
}
