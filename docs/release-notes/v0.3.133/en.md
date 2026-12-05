- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Removed `--no-auth` in standalone WebUI to prevent DNS rebinding**: For security, standalone WebUI (`ecpa-web`) has removed the `--no-auth` flag and `ECPA_WEB_NO_AUTH` environment variable and now always requires login authentication. Existing startup scripts using `--no-auth` or `ECPA_WEB_NO_AUTH` must remove them and use the auto-generated login password or set/reset one on startup via `--password <PASS>` or `ECPA_WEB_PASSWORD` (updating the password immediately invalidates existing sessions, and empty or whitespace-only values are rejected).
- **More reliable DeepSeek Harness process-group termination on macOS / Linux**: Stopping a DeepSeek Harness process tree now signals the target process group directly and ignores already-exited processes, avoiding failures caused by external `kill` invocation or exit races.

## Changed

- **Cleaner model display in Usage Records request details**: Removed the redundant "Model mismatch" badge and tooltip text from the request log table, hover tooltip, and detail drawer while continuing to display the actual response model name.
- **Bundled CPA core updated**: Updated the bundled CLIProxyAPI core from `8.1.15` to `8.1.16`.
