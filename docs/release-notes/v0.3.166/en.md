- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- Fixed update progress jumping backward and incorrect pending versions during manual updates. Once you install a core manually, the previously queued core will no longer install on the next launch, even if the new core fails to restart.

## Changed

- Manual updates take priority over background checks and downloads. Saved updates stay queued, and installations already in progress continue uninterrupted.
- Updated the bundled CPA core to 8.1.43.

## Added

- **New z.ai Coding Plan connections use Codex Responses by default.** Codex offers seven reasoning levels for GLM-5.2, GLM-5.3 (including Flash and FlashX), and GLM-5.4, with `max` as the default. Each model maps these options to its supported reasoning strengths.
- Existing Chat Completions connections still work but may offer fewer levels. If you see a reminder when opening API Access, add your API key again under z.ai Coding Plan and verify the new connection before deleting the old one.
- **Antigravity CLI (agy) now supports multiple models.** Choose a default model in Agent Configuration and apply the settings. After launch, use `/model` to switch between models available to that API key.
- After setup, you can copy the PowerShell or Bash / Zsh commands and run them in a terminal in your project directory. The copied commands contain your full API key. Keep them private.
