- 關於軟體，如果您有任何問題或建議，請透過 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 回饋，我們會盡快處理。

## 修復

- 修復 Windows 智能體偵測可能誤命中 `Microsoft\WindowsApps` 佔位程式、VS Code `copilot-shim`、Python `Scripts\pi.exe` 或直接偵測 OpenCode 桌面端主程式的問題，並在命中桌面端目錄時優先解析內建 `opencode-cli.exe`。

## 優化

- **通用 CLI 路徑掃描增強**：新增對 mise、asdf、n、nvm、fnm（含 Windows 預設別名目錄）、Scoop、Yarn、pnpm、Go 與 Python 使用者目錄的自動掃描；macOS 與 Linux 桌面啟動時自動補齊登入 Shell 的 `PATH`，Windows 登錄檔 `PATH` 支援遞迴展開巢狀環境變數，減少已安裝工具漏檢。
- **多智能體專屬路徑與設定目錄補齊**：補齊 Claude Code、Codex（Windows 獨立安裝包）、OpenCode（支援 `OPENCODE_INSTALL_DIR` 與 `XDG_BIN_DIR`）、Antigravity CLI（`~/.gemini/bin`）、VS Code Copilot（標準應用程式目錄兜底）、Kimi Code、Grok Build、Pi 的常見安裝位置，並支援 Oh My Pi 的 profile 設定目錄。
- **Claude Desktop 跨平台識別增強**：Windows 支援 Squirrel 安裝目錄、Program Files、登錄檔項目、MSIX/AppX 套件與資料目錄識別；Linux 支援依資料目錄識別並在 Flatpak 沙箱下自動退回宿主 `~/.config`。
