- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Stopped auto-filtering to problem credentials on navigation**: Opening Credential Files from the sidebar now shows all credentials by default even when accounts need re-authentication, and the top warning banner toggles between problem accounts and all credentials in one click.
- Kept kernel YAML valid and editable when deleting the last model alias in a channel by indenting the serialized empty sequence (`[]`) past its parent key.

## Added

- **Added an OAuth auto-open preference for standalone WebUI**: Added an Auth Link selector at the top of the OAuth Login page to switch between opening in the current browser and manual copy only (persisted locally). When auto-open is disabled, OAuth login, plugin OAuth, credential re-authentication, and Easy Mode display the authorization link without popping open a new tab, and manual link opening in the plugin OAuth dialog now works in that mode.
