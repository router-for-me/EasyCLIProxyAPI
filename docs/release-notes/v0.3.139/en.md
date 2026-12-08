- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- **Fixed ACP bridge losing routing priority and weight across restarts and model syncs**: Updating the managed ACP provider (`ecpa-antigravity-acp`) now merges in place for both v8 and legacy `config.yaml` schemas, preserving routing priority, weight, custom fields, and list position; if no account is ready during startup restore, the entry is disabled with an empty model list instead of being deleted (manually disabling the bridge still removes the entry).
- **Fixed missing favicons and touch icons in the standalone WebUI**: Bundled `favicon` and mobile touch icon assets and served them without requiring login so browser tabs and home-screen shortcuts display the app icon properly.

## Added

- **Added the Global GitHub Token settings card and unified GitHub API authentication**: Added a **Global GitHub Token** card under **Settings → Service & access** and upgraded the matching field under **Config Management → Server** with reveal/hide toggling and a shortcut to create a no-scope GitHub personal access token. Plugin store queries, panel updates, CPA kernel version lists, Codex model catalog updates, and cloud sensitive-word imports now share `server.github-token` (taking precedence over `GITHUB_TOKEN` and sent only to `https://api.github.com`) to help avoid the 60/hour anonymous rate limit.
