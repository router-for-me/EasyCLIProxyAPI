- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- Fixed manual `config.toml` listen host or port edits (including UTF-8 BOM and `localhost`) failing to sync with the built-in CPA core, failing to trigger a restart, or being overwritten.
- Fixed core health checks being unexpectedly reset by background model refreshes or non-core agent config events, and preserved the full error cause chain and timeout wording on probe failures.
- Fixed being unable to disconnect Codex and other supported agents (excluding Pi) when their configuration needs repair, is not detected as connected, or uses native OAuth.
- Fixed dropdown menus causing layout shifts or losing scroll position when options update, sticky headers bleeding through on scroll, auto-update checkbox styling, and missing current version display in Version Management on standalone WebUI (`ecpa-web`).

## Changed

- **Bundled CPA core updated to 8.1.10**.
- **Randomized default secrets and standalone WebUI password auth**: New built-in CPA setups now generate strong random secrets instead of `123456` (existing configs can rotate keys in one click and reveal or copy the core management key in Quick Configuration). Standalone WebUI now uses an independent login password separate from the CPA management key: first launch auto-generates a strong random password printed once to stdout and stored hashed under `[webui]` in `config.toml`; it can be changed in the UI or reset via `--password` / `ECPA_WEB_PASSWORD`, immediately invalidating other sessions.
- Unified tabbed page headers into a single-row frosted topbar, persisted sidebar group and plugin submenu expansion, and refined plugin settings, Agent Configuration connection states, Service & Access row alignment, and OAuth login layouts.

## Added

- **In-app self-update for standalone WebUI**: Portable Linux / macOS / Windows `EasyCLIProxyAPI-web` builds can now upgrade online from Version Management and reconnect automatically (Docker, non-portable installs, and upgrading from earlier versions still require manual replacement).
- **Unified `config.toml [webui]` config and login security**: Standalone WebUI settings now live under `[webui]` in `config.toml`, allowing listen host/port edits in Quick Configuration → Service & Access (applied after restarting `ecpa-web`), alongside 30-day persistent login (default 12 hours) and trusted reverse-proxy CIDRs. Legacy `webui.toml` is no longer read automatically—migrate existing settings to `[webui]` or CLI/env options.
- **Local YAML fallback recovery**: When the built-in CPA Management API is unreachable due to an invalid or hashed management key, Configuration Management now lets you edit local `config.yaml` directly to enable remote control and set a new plaintext management key to restore access.
- When the built-in CPA core listens on `0.0.0.0` or `::`, the Home page now displays the full listen address and lets you switch between copying **LAN** and **Local** client endpoints.
