- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Standalone WebUI plugin connection and model-loading errors**: Added authenticated local CPA API proxy routes (`/v1/*`, `/v1beta/*`, `/openai/v1/*`, `/backend-api/codex/*`, and `/healthz`) that forward client API-key headers instead of falling back to frontend HTML. Responses now stream without a 60-second total timeout or SSE buffering, plugin bootstrap populates `apiBase` and preserves same-origin WebUI session cookies when plugins pass `credentials: 'omit'`, and local core redirects are rewritten to relative paths.
- **Clipboard copy failures over plain HTTP LAN WebUI**: Unified all copy actions across the app (including the Home "Connect to CPA" card, Credentials, Quota, Configuration, OAuth, Plugins, and Usage) to fall back to a compatible selection-copy path with modal focus handling when the async Clipboard API is unavailable or rejected in non-HTTPS contexts.

## Changed

- **Bundled CPA core updated**: Updated the bundled CLIProxyAPI core from `8.1.13` to `8.1.14`.
