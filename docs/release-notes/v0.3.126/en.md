- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Codex reset credits redeem earliest-expiring first**: Fixed manual Codex rate-limit reset redemption leaving credit selection to server default order; the client now refreshes available credits before redemption and explicitly passes the earliest-expiring `credit_id`.

## Changed

- **Redesigned live routing topology**: Rebuilt the live routing view as a three-column Client → Model → Credential & Provider topology showing 1-minute request rates, failure counts, and cooldown recovery countdowns for rate-limited or quota-exhausted targets.
- **OAuth login dialog & featured plugin entry**: Moved built-in OAuth sign-in into a centered dialog with login link regeneration (also added to plugin OAuth dialogs), aligned OAuth card heights with single-row account previews, and added direct links to ECPA Featured Plugins in the intro banner and a More Platforms card.
- **Bundled CPA core updated**: Updated the bundled CLIProxyAPI core from `8.1.10` to `8.1.11`.

## Added

- **Community Ranking**: Added Overall, Usage, Cache Reuse, Reliability, and First-Token Latency leaderboards under Usage → Community Ranking (across Today, Yesterday, Last Week, Last Month, This Year, and All Time, available in both desktop and standalone WebUI). Bind a seat via GitHub OAuth to participate (requires CPA `v8.1.0` or newer with `server_id` enabled); scheduled upload starts off by default, and you can upload manually from the page header or toggle scheduled upload to expand quick presets and a 30-second to 24-hour custom interval selector.
