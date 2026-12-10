- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Fixed Pi provider plugin management failing in external CPA mode**: Checking for updates, installing, updating, repairing, and uninstalling the Pi provider plugin now work when connected to an external CPA instance and write the active external CPA address and selected API key.
- **Fixed stale Pi `auth.json` credentials causing request authentication mismatches**: Status inspection now detects conflicting `cliproxyapi` (or custom `providerId`) entries in `auth.json` and normalizes trailing slashes on `baseUrl`; applying, repairing, or writing the base template clears only the conflicting entry while preserving other providers and removes the model cache.
- **Fixed custom Pi configuration directory forwarding and hidden plugin errors**: Plugin package commands and Pi CLI launch now forward `PI_CODING_AGENT_DIR` when a custom directory is configured; plugin rollback errors retain the underlying failure details, and the Apply button now shows a loading indicator during Pi installation and repair.

## Changed

- **Improved environment isolation when launching Pi CLI**: When Pi has a valid configuration managed by EasyCLIProxyAPI, launching it now clears `CLIPROXYAPI_API_KEY` and `CLIPROXYAPI_BASE_URL` in the launched terminal process (including Windows Terminal) so stale host environment variables do not override `cliproxyapi.json`, while leaving unconfigured setups untouched.
