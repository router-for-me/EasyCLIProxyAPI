- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Native ACP client tool calls and long conversations**: Fixed macOS local MCP sockets inheriting nonblocking mode (which could drop tool frames or return HTTP 502), avoided conflicts between client-declared `toolSummary` arguments and the official Antigravity CLI, and accepted CPA placeholder `thought_signature` values during history matching. Empty turns after a returned tool result now attempt one bounded continuation, and ACP request body and prompt limits increased from 1 MiB to 16 MiB (response limit stays 1 MiB).
- **OpenCode model context and output limits**: OpenCode now merges CPA runtime context windows and the external model capability catalog, writing `limit.context` (falling back to `500000`) and `limit.output` (default `128000`, capped at the effective context window) into `opencode.json` while preserving existing positive user values to prevent premature compaction on custom models.
- **Brazilian Portuguese (pt-BR) UI text overflow**: Shortened overly long pt-BR labels across Usage, Pricing, Data Management, Version Management, Quick Config, and Credential Search to prevent column overlap and clipped buttons.

## Changed

- **Bundled CPA core updated**: Updated the bundled CLIProxyAPI core from `8.1.12` to `8.1.13`.
- **Per-provider and per-plugin quota filter tabs**: The Quota and Credentials pages now share one pill filter strip with an individual tab, logo, and credential count for every built-in provider and plugin instead of one combined plugin bucket; clicking the active tab returns to All.

## Added

- **StepCode client integration and usage tracking**: Added StepCode to local agent clients with native configuration and restore support (desktop app auto-discovery on Windows and macOS; restart StepCode and start a new session after applying), plus Agent Usage import and per-model deduplicated stats for local StepCode session logs.
- **Antigravity prompt rules in native ACP**: New native ACP sessions can now apply explicitly configured `oauth.providers.antigravity.sensitive-words`, `sensitive-words-replace`, and `sensitive-patterns-replace` rules to system/developer instructions (off by default; user messages, tool descriptions, and tool results are not rewritten).
