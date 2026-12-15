- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Fixed lost project assignments and missing API-mode sidebar projects after Codex session sync**: Historical session sync now reads migrated project mappings from the newer Codex desktop SQLite settings to preserve local project assignments, and restores shared local and remote projects into the API-mode sidebar order without altering other account preferences.
- **Fixed console window flashes during background CLI probes on Windows desktop**: On Windows desktop, startup and configuration file watchers no longer run agent CLI probes immediately in the background; instead, the cached status is cleared and reloaded on demand when opening Agent Configuration.
- **Fixed Privacy Mode masking for overlapping identities, special characters, and Unicode text**: Overlapping account identities are now matched longest-first in a single pass so shorter substrings do not break longer masks; literal `$` characters are no longer expanded as replacement tokens, and original Unicode spellings are preserved for matching.
- Fixed Codex account syncing to WSL leaving managed `openai_base_url` entries behind, and automatically rolled back `config.toml` if writing the auth file fails.

## Changed

- **Improved Codex historical session sync reliability and workflow**: Session rollout files are now rewritten via streaming line-by-line I/O in parallel with pre-publish read-back verification, a pre-sync confirmation dialog that verifies the target provider, and an independent post-sync check of all session files and SQLite rows that highlights unresolved or locked items; Agent Configuration also adds a "Sync Historical Sessions" shortcut in the Codex action bar when using the default config directory (quit Codex before syncing).
- **Unified Codex provider identity across API key mode and CPA OAuth**: Both modes now default to `cpa-gui`, with API key mode also configuring `openai_base_url` so older `openai` sessions continue routing through CPA; the provider identity toggle is now shown only in CPA OAuth mode.
- Simplified the quota refresh button labels on the Quota Management and Auth Files pages when filters are active so toolbar buttons stay concise.
