- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Fixed Antigravity models showing internal `MODEL_*` enums in Agent Usage**: Internal Antigravity `MODEL_*` enum identifiers are now detected and filtered so actual model names are resolved from the native conversation database first, and existing local Antigravity usage files containing `MODEL_*` records are automatically queued for rescanning.

## Added

- **Added Core Management Key setting under Service & Access**: Added a Core Management Key (`management.secret-key`) row to the **Service & Access** card in Quick Configuration with masked preview, on-demand reveal and copy, secure key generation, and key rotation for both built-in local and external remote CPA instances, including a one-click replacement prompt if the legacy default key `123456` is detected.
