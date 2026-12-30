- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Window WebView clipping during resize on Windows desktop**: Fixed an issue on Windows desktop where dragging to resize the window or changing display DPI scaling could clip the main view or leave it out of sync with the window bounds. The main view now tracks physical client bounds directly during live resizing and verifies and refreshes them after resize completion, display changes, or DPI changes to prevent layout misalignment.

## Changed

- Updated the bundled CPA kernel to `8.1.41`.
