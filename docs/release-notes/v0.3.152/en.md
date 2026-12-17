- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Added

- **Added Antigravity `v2.41.1` isolated-copy build support**: Added `v2.41.1` language-server patch layouts for Windows x64 and macOS Apple Silicon. On Windows, official installations at `v2.40.0` or later that include `agy-desktop-helper.exe` and `agy-desktop-rtc.exe` now pass directory verification and copy those helper binaries into the isolated copy.

## Fixed

- **Fixed inaccurate source validation messages in Antigravity Management**: When an official installation meets the minimum version requirement but fails file verification, the UI now reports the verification failure and underlying error instead of saying the version is incompatible. The source badge now shows a warning state whenever building is unavailable, and the Source section displays the failure notice inline.
