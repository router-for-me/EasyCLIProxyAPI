- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Fixed standalone WebUI self-updates under `systemd` and other process supervisors**: Standalone WebUI (`ecpa-web`) on Linux and macOS now performs in-place atomic replacement followed by a same-PID `execve` reload, with a pre-swap `--version` verification check and automatic rollback if startup or runtime acceptance fails. Services stay `active (running)` with continuous logs instead of having the update helper terminated by `systemd`'s default `KillMode=control-group` (takes effect on upgrades from `v0.3.134` onward; units previously switched to `KillMode=process` can revert to the default after upgrading). Read-only install directories are now reported upfront during update checks, and the official `systemd` service template now includes `/opt/ecpa` in `ReadWritePaths` by default.
- **Improved Linux wrapper-script client detection and desktop app restarts**: Detection now follows launcher wrapper scripts for VS Code and DeepSeek Harness CLI installations, improves Linux desktop process matching during stop and account-switch operations, and fixes `.app` bundle targeting when restarting clients on macOS.

## Added

- **Linux Codex Desktop detection and lifecycle support**: The desktop app now detects Codex Desktop on Linux across `.desktop` entries, AppImage, Flatpak, Nix, and standard installation directories (while ignoring browser WebApp shortcuts), supporting version reading, panel restarts, and automatic client restart during account switching.

## Changed

- **Bundled CPA core updated**: Updated the bundled CLIProxyAPI core from `8.1.16` to `8.1.17`.
