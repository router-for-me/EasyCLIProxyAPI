- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Home Overview synced with Usage Records time range**: The Home Overview now follows the time range selected in Usage Records (including all presets and persisted custom start/end bounds) instead of staying fixed to the last 24 hours, with throttled live usage refreshes on new requests and cross-tab synchronization.
- **OAuth model exclusions aligned with core inheritance**: Saving provider-level OAuth exclusions no longer overwrites per-credential `excluded_models`. Non-empty per-credential rules override provider defaults, while clearing them restores inheritance.
- **ZCode integration stuck in Needs Repair**: Updating or repairing ZCode configuration now keeps the active default model in `personalModelIds` and model ordering, falls back to the first available model when a previous default is removed, and updates the default selection when unchecking the active model in the catalog editor.
- **ACP cross-account replay and diagnostics stability**: Stopped replaying requests to another account on permission denials, explicit account restrictions, or ambiguous upstream failures while retiring affected sessions; added text-only handling for Claude Code conversation summaries and error reporting for empty upstream turns; Antigravity Manager diagnostics now use automatic tool selection for `acp/` models and distinguish missing from incompatible desktop installations.

## Changed

- **Bundled CPA core updated**: Updated the bundled CLIProxyAPI core from `8.1.14` to `8.1.15`.

## Added

- **Per-model `multi_agent_version` editing in Codex model catalog**: Added a per-model `multi_agent_version` selector (Client default, `v2`, `v3`, `v1`, Disabled, while preserving other inherited values) in the Codex model catalog editor so custom models can enable subagent collaboration tools in the Codex v2 runtime (defaults remain unchanged, and tool availability also depends on Codex settings).
- **Brazilian Portuguese (`pt-BR`) translation coverage**: Added full `pt-BR` translations for Antigravity Manager and synced missing `pt-BR` UI keys.
