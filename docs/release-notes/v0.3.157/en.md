- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Added

- **Plugin logos in the sidebar**: Sidebar navigation entries for installed plugins now display each plugin's own logo, falling back to the default icon when missing, unavailable, or when the core is stopped (without fetching remote logos while stopped).

## Fixed

- **Fixed model-level cooldowns marking the entire credential as cooling in Live Routing**: When only specific models on a credential are cooling down, the target credential node is no longer shown as resting; instead, affected model nodes show the cooling route count with per-route details and recovery times in the tooltip.
- **Fixed external CPA model-catalog refreshes triggering local Codex catalog sync**: Refreshing model catalogs while connected to an external CPA now refreshes only the external server and skips syncing the local built-in managed Codex model catalog.

## Changed

- **Updated bundled CPA core**: Updated the bundled CLIProxyAPI core from `8.1.31` to `8.1.32`.
