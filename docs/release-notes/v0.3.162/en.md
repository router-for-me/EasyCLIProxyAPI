- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Safer client API key updates and live reload**: Editing, rotating, or importing YAML client API keys on startup no longer leaves revoked keys behind or clears authentication unexpectedly. Unquoted numeric/boolean keys keep their original spelling, legacy `auth.providers.config-api-key` entries migrate automatically, and authentication is cleared only when an empty list `[]` is explicitly set.
- **Privacy mode masking**: Fixed masking edge cases for short account IDs, emoji/Unicode graphemes, and identifiers starting or ending with `@`. Proxy URL userinfo is protected first, and credential filenames without `account_id` are also masked in the credential list and detail drawer.
- **Credential history time range**: Credential history now uses actual first and last request timestamps, displays single-request histories properly, and falls back cleanly to 30-minute and hourly buckets on older servers.
- **ACP long generation timeout**: Raised the ACP `session/prompt` generation and response collection timeout from 120s to 600s (720s when waiting for tool calls) to prevent premature timeouts on long responses.
- Prevented crashes on non-ASCII Claude model names or paths, and preserved unedited models when saving a partial ZCode model catalog refresh.
- Fixed saving the first OAuth excluded-model rule when the kernel returns `null`, and stopped local reverse proxy validation errors from clearing an already running proxy state.

## Changed

- Updated the bundled CPA kernel to `8.1.38`.
- Localized common sign-in and password-change errors in the standalone WebUI, standardized the login checkbox and Antigravity model dialog selects, and filled in missing localized UI copy.
