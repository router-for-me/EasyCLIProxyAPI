- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Changed

- **Standalone WebUI now explains why an update is unavailable.** If Version Management finds a new version but hides **Update Now** because it cannot write to the installation directory or its `cpa-core` subdirectory, the application card shows the affected path and distinguishes a read-only directory from missing write permissions for the service account. You can still configure core updates separately.
- On Linux, the warning links to a [troubleshooting guide](https://github.com/router-for-me/EasyCLIProxyAPI/blob/main/docs/headless-webui.md#webui-update-permissions) covering directory permissions and systemd’s `ReadWritePaths`. After changing the service configuration, restart the service and select **Check for Updates** again.
