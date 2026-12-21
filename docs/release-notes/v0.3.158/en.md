- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Added

- **Select Codex reset credits and auto-clear cooldowns**: Resetting Codex quota from the Quota or Auth Files page now lets you choose which reset credit to redeem along with each credit's expiration time; once the server confirms the reset, the credential's cooldown is cleared automatically (if cooldown clearing fails, the app prompts you to clear it manually without redeeming another credit).

## Fixed

- **Fixed macOS standalone WebUI automatic updates and code signing**: The macOS standalone WebUI binary is now code-signed; with automatic updates enabled, app updates automatically restart the WebUI while keeping the running core active (other platforms and update targets still install on next launch). Also fixed rollback executable resolution after a failed update and stopped persisting plaintext `--password` flags in relaunch arguments.
- **Fixed configuration file watcher accessing unrelated files**: The configuration watcher now matches events against full tracked paths instead of probing unrelated files in watched directories.
- **Fixed Antigravity copy architecture matching on macOS and missing local Electron ZIP handling**: Building an isolated copy now selects the Electron runtime matching the original Antigravity installation's architecture and adds support for Antigravity `2.42.0` on macOS Apple Silicon (ARM64). Added warnings when running under Rosetta or when an existing copy's architectures mismatch, automatic fallback to a cached runtime if a previously selected local ZIP disappears, and a one-click option to restore automatic Electron selection.
- **Fixed Codex OAuth speed aliases losing `service_tier` during Responses compaction**: Codex OAuth speed aliases (`priority` / `ultrafast`) that do not share a name with an OpenAI-compatible provider now also match Responses compaction requests so their `service_tier` override stays active.

## Changed

- **Unified OAuth dialog for credential reauthentication**: Reauthenticating an OAuth credential from Auth Files or Quota now opens the full OAuth login dialog, allowing you to copy the authorization link or device code, submit a callback URL for supported providers, or restart sign-in—including in environments without local browser launching such as the standalone WebUI.
- **Updated bundled CPA core**: Updated the bundled CLIProxyAPI core from `8.1.32` to `8.1.35`.
