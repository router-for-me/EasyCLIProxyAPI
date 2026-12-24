- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- Codex `apply_patch` and multi-agent optimization V2 now stay off after saving or restarting if you disabled them in an older configuration. When both formats are present, each setting in `client.codex` takes precedence.
- Resetting either switch under Quick Configuration → Models & requests could fail to save when a configuration mixed old and new formats. Both switches default to on.
- Filled in missing Japanese, Russian and Brazilian Portuguese text and corrected the provider name in the session history prompt shown when switching Codex providers.

## Added

- Select Türkçe (Turkish) from the language menu in the desktop app or standalone WebUI. The app remembers your choice and the desktop tray menu also supports Turkish.
