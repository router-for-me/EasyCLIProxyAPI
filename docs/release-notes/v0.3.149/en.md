- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Added

- **Antigravity isolated-copy builder now supports newer releases above the minimum version**: Official Antigravity installations are no longer limited to an exact allowlist. Any release at or above the minimum version (`v2.35.1` on Windows and macOS Apple Silicon; `v2.36.0` on macOS Intel) can be used to build an isolated copy, automatically selecting the latest compatible patch layout and validating the staged server binary before writing (known Windows builds still verify SHA-256, while newer builds skip pinned digests and keep directory integrity checks).

## Changed

- **Refined Antigravity source status and build button states**: Source inspection now displays the detected version and minimum required version instead of an exact supported-version list, and the top "Build Isolated Copy" button is now disabled when the platform is unsupported or the isolated copy is already running.
