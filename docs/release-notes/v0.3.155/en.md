- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Fixed dialog close buttons and confirmation actions becoming unresponsive when clicks are intercepted**: Extended the pointer-fallback handling from the Model Health Check dialog to all shared dialog close buttons as well as Confirm and Cancel buttons in confirmation dialogs (such as credential deletion). When a WebView swallows a click, a completed trusted primary press and release on the same enabled button still activates it once without interfering with keyboard or assistive input.
- **Fixed dialogs reading stale Escape-key state while busy**: The overlay stack now reads the latest Escape handler and prevention flag dynamically, preventing busy dialogs from closing via `Esc` based on outdated registration state.
