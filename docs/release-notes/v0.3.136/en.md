- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Fixed page rendering crashes when adding custom models and editing forms**: Resolved deferred DOM event reads inside state updaters across custom model editing, OAuth model rules, Codex/ZCode model catalogs, TLS settings, and usage column preferences, and fixed row key misalignment after selecting multi-alias models.
- **Fixed dialog and interactive UI state bugs**: Resolved model price creation locking the input to read-only after the first character, provider health checks clearing results or snapping back when toggling models, standalone WebUI failing to open log dialogs, stuck loading states in ranking OAuth checks and Antigravity custom source fetches, Codex session multi-select getting trapped after deleting all items, ZCode subagent saving after load failures, and IME composition keys unintentionally dismissing dialogs.
- **Fixed data and edge-case stability issues**: Resolved concurrent migration races and timing edge cases in local Agent usage tracking, crashes on malformed remote endpoint URLs, invalid account expiry sorting, and local update indicators appearing in remote mode.

## Changed

- Updated the bundled CPA kernel to `8.1.18`.
- **Improved in-app update detection and upgrade experience**: Unified version management page state with global update status, improved version comparison, reset cached update state when switching download sources, and hardened portable package replacement and rollback so more environments can upgrade directly in-app with accurate failure reporting.
- **Polished Agent Usage ranking tabs**: Updated the bottom tab labels to clarify grouping by model, Agent source, and time details, added consistent count badges across all three tabs, and restored clear segmented container borders across light and dark themes.

## Added

- **Added generation speed (TPS) metrics to Agent Usage**: Added a Speed column across the Models, Agent Sources, and Time Details tables under Usage → Agent Usage, displaying weighted exact and estimated TPS separately with hover tooltips for methodology and timing details. Running a sync after upgrading backfills durations for local sessions while preserving archived history.
