- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Kept the model health dialog responsive during bulk checks**: Optimized state updates and row rendering in the Access & Routing health check dialog so the UI stays responsive when probing large model lists.
- **Deduplicated Plugin Store cards across sources**: Excluded ECPA Featured registry entries (which already have their own tab) from the Plugin Store tab and grouped duplicate listings by repository while keeping multi-plugin repositories separate.
- Improved provider health stream parsing for multiline `data:` SSE events, `\r`/`\r\n` line endings, UTF-8 BOM-prefixed SSE, and RFC 7464 JSON text sequences (`0x1e`-delimited) to reduce false probe failures.
- Preserved leading and trailing whitespace in server path picker selections so clicking a directory whose name ends with a space or tab no longer opens a different trimmed path.

## Changed

- **Enabled `management.allow-remote` by default in built-in CPA config templates**: Newly generated configs without an explicit setting now default to `true` (existing explicit values are preserved, and remote management access still requires the core management key).
- Published usage exports atomically via a same-directory temporary file and sync before replacement so failed or interrupted writes never truncate existing exports or leave partial files behind.

## Added

- **Updated the bundled CPA core to `8.1.25`**.
- **Upgraded Antigravity Management**: Added per-model Orchestrator execution context caps and an Orchestrator-only toggle, one-way global MCP config (`mcp_config.json`) sync and project history (`config/projects`) sync, macOS Intel support for one-click isolated copy builds, and output token and request status columns in call diagnostics.
- **Exposed `Fast` and `Ultrafast` speed tiers across all managed Codex catalog models**: Preserved runtime speed tier metadata from the core while ensuring every model in the generated Codex catalog includes both `Fast` (`priority`) and `Ultrafast`.
- Persisted `session_id` and `parent_session_id` in usage records and returned them in usage event queries.
- Completed Brazilian Portuguese (`pt-BR`) translations for Account Switch and recently added UI labels.
