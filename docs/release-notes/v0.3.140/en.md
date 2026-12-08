- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Fixed ACP client tool calls failing (HTTP 502) with Antigravity CLI 1.5.26**: Adapted to Antigravity CLI 1.5.26 lazy-loading MCP tools through `call_mcp_tool` by approving permission requests targeting `api_client` for tools declared in the active session (as well as `Run `-prefixed eager tool titles), and requesting eager schema loading for `api_client` on tool sessions to avoid extra schema-read round trips. Undeclared tools and other MCP servers remain rejected.
- **Fixed bridge-rejected tool permission requests cooling down the ACP account pool (HTTP 429)**: When a turn ends empty or stops early because the bridge itself rejected a disallowed tool permission request, it is no longer treated as a retryable upstream failure and will not fail over or place healthy pool accounts into cooldown.
