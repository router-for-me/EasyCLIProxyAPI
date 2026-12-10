- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Fixed hangs during model health checks and provider probes**: Moved probe usage persistence off the request path and added timeout guards and grouped backend cancellation, so stopping a check or closing the panel aborts in-flight probes promptly instead of stalling the UI.
- **Fixed exposed models disappearing from Home and Model Health during cooldown**: When the core omits cooling models from `/v1/models`, enabled API model configurations and registered models from enabled credentials now keep them visible while honoring disabled states, exclusion rules, aliases, case sensitivity, and prefix settings (API models supplied only by implicit provider defaults still depend on the core list).
- **Fixed dark theme muted surfaces and the quota credit summary box**: Dark muted containers now follow the active theme's soft surface color instead of a fixed black background (fitting Midnight, Graphite, Warm Charcoal, and custom dark themes), and restored inner padding on the quota card credit balance and reset expiry box.

## Changed

- Updated the bundled CPA core to `8.1.20`.

## Added

- **Sponsor section on the API Access page**: Fetches remote sponsor entries with local caching and a collapsible header, hiding automatically when disabled or unavailable.
