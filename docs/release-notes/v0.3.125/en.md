- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Embedded plugin page layout on direct open**: Fixed missing container styles when opening a plugin page directly before visiting the Plugins page due to lazy-loaded stylesheets, ensuring full-height layout renders properly right away.
- **Cached plugin logos disappearing**: Fixed cached plugin logos being hidden after mount or when returning to the Plugins page; installed plugins without a local icon now fall back to their plugin store logo, and clicking Refresh retries only failed logos without hiding already loaded ones.
