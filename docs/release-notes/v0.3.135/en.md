- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Hardened Codex session sync and repair for compressed rollouts and history offsets**: Codex session scanning, context editing, and metadata repair now handle Zstd-compressed `.jsonl.zst` rollout files while preserving logical `.jsonl` paths in SQLite `threads.rollout_path`. Rewrites also update byte offsets in `thread_history` projection databases and respect writer locks and backups to prevent sync errors on concurrent or compressed sessions.
- **Disabled automatic local Agent usage sync by default**: When no interval is explicitly saved, background sync for local Agent usage now defaults to Off. While Off, opening the page (including on first visit or after clearing history) no longer triggers automatic scanning—use "Sync now" or the header refresh button instead (existing explicitly saved intervals are preserved).

## Added

- **System prompt editor support for StepCode**: Enabled the shared system prompt editor for StepCode across standard and embedded agent configurations, syncing the managed `cpa-gui` `baseUrl` in `models.json` with the local prompt proxy. Rewrites preserve StepCode dynamic workspace, skills, environment, and working-directory sections, handle CRLF line endings, and skip compaction and prompt-optimization helper calls.
- **Standalone web search declaration for managed Codex provider**: Configuring Codex with the local proxy now sets `supports_standalone_web_search = true` on `model_providers.cpa-gui`, and restoring the original configuration reverts it cleanly according to the user's backup.
- **Reminder when local Agent auto-sync is enabled**: In local mode, if any non-off background sync interval is active, a one-time dismissible banner appears at the top of the app with quick "Turn off auto-sync" and "Adjust interval" actions, paired with a persistent reminder under Agent Usage → Agent usage storage recommending manual sync or a longer interval to reduce disk I/O and CPU usage.

## Changed

- **Broad frontend and backend performance improvements**: The frontend now lazy-loads locale bundles, page-specific stylesheets, the CodeMirror editor, and anime theme wallpapers on demand. The backend adds 30-minute usage rollups and indexed queries, streaming JSONL/rollout parsing with parallel incremental local Agent usage sync, streaming proxy/updater transfers, and account/quota caching for faster startup and smoother interaction.
