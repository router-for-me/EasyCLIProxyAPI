- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Added

- **Show only models you’ve used.** In Usage → Price Statistics, select Used to see models with requests in the current reporting period and filters. Unused built-in models are collapsed by default and appear automatically when used.
- Filter by pricing status and source, then sort by estimated cost, requests, token usage, or model name. The page remembers your filters and sort order.
- **Hide or restore multiple models and delete manual prices in bulk.** Hiding models leaves cost estimates unchanged. Deleting manual prices keeps request history and built-in and synced rates intact, but may change historical cost estimates.

## Changed

- The built-in price list grew from 186 to 256 entries, including GPT-6.3 Astra, Claude Opus 5.6, Claude Sonnet 5.6, and Gemini Helium. We also updated 10 existing rates.
- Updated the bundled CPA core from `8.1.35` to `8.1.36`.

## Fixed

- Claude Code connections no longer show “Needs repair” when `CLAUDE_CODE_AUTO_MODE_SERVER` is unset or set to `1`. Repairing a connection or updating its configuration preserves your setting.
- The Antigravity quota page now shows group descriptions even when the provider returns no quota details for the group.
- Fixed underestimated costs for GPT-6.1, GPT-6.2, and GPT-6.3 requests using `fast` or `priority`.
