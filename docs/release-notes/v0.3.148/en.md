- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Fixed the Model Health Check error banner covering dialog actions**: On the API Access page, model-list refresh errors now render inline above the list instead of overlapping the dialog footer on shorter viewports or long lists, so configured models can still be checked and the dialog closes normally.

## Changed

- **Updated bundled CPA core**: Updated the bundled CLIProxyAPI core from `8.1.25` to `8.1.27`.
- **Refined Agent Configuration notice and API key layout**: The connection-blocked notice is now hidden on the Session Management tab, keeps a fixed height above the scrollable content, and displays model names as compact monospace chips; the API key selector and action button in Configuration Management also use cleaner responsive spacing and dividers.
