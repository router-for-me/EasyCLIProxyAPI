- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Fixed Codex session list masking saved session names**: When a session has both a saved name and an original title, the list now displays the saved name first and falls back to the title only when no saved name is set.
- **Fixed Codex session sync promoting attached side chats into the main sidebar**: Session synchronization now skips backfilling side chats attached to a parent conversation into the local root catalog and automatically cleans up previously backfilled local entries, while still syncing their provider settings and preserving parent links, transcripts, and remote catalog entries.
- **Fixed Agent Usage missing Antigravity sessions run in Orca**: Agent Usage now scans Antigravity session slots under Orca's standard `agy-sessions` user data directories on macOS, Linux, and Windows (excluding the rare Windows cross-drive fallback path).
