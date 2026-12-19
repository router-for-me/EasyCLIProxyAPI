- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Fixed dialog key collisions after consecutive saves**: On the API Access page and shared confirmation dialogs (such as delete confirmations), the Model Health Check dialog and confirmation dialogs previously used bare numeric React keys that could collide with floating save notices sharing the same sequence number. Both dialogs now use distinct key prefixes so opening, interacting with, and closing them after consecutive saves work reliably.
