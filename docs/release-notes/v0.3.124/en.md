- If you have any issues or suggestions regarding the software, please share them via [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) or [Discord](https://discord.gg/PxvX4D9kgs), and we will address them as soon as possible.

## Fixed

- Prevented Windows agent detection from picking up `Microsoft\WindowsApps` stubs, VS Code `copilot-shim`, unrelated Python `Scripts\pi.exe`, or the OpenCode Desktop GUI binary directly (resolving the bundled `opencode-cli.exe` sidecar instead when present).

## Changed

- **Broader CLI path discovery**: Added automatic scanning for mise, asdf, n, nvm, fnm (including Windows default alias directories), Scoop, Yarn, pnpm, Go, and Python user directories; GUI launches on macOS and Linux now include the login shell `PATH`, and Windows registry `PATH` expansion resolves nested environment variables.
- **Per-agent installation and config path coverage**: Added standard and environment-based install locations for Claude Code, standalone Windows Codex installers, OpenCode (`OPENCODE_INSTALL_DIR` and `XDG_BIN_DIR`), Antigravity CLI (`~/.gemini/bin`), VS Code Copilot (fallback standard app directories), Kimi Code, Grok Build, and Pi, plus Oh My Pi profile config directories.
- **Improved Claude Desktop detection**: Added Windows Squirrel, Program Files, registry, expanded MSIX/AppX, and data-directory detection, as well as Linux data-directory detection with host `~/.config` fallback under Flatpak.
