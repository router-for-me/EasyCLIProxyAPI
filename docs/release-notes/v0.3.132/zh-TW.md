- 關於軟體，如果您有任何問題或建議，請透過 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 回饋，我們會盡快處理。

## 修復

- **Linux 登入 Shell 探測逾時與快取失效**：修復 Linux 下互動式登入 Shell 探測在關聯終端時被作業控制訊號掛起並永久快取空結果的問題；現改用獨立工作階段執行、放寬逾時至 10 秒並支援多種回退方式，手動重新整理偵測時會自動重試失效快取。
- **Linux AppImage 環境污染主機用戶端**：在 Linux AppImage 環境下探測或啟動外部用戶端與終端時，自動清理掛載目錄注入的 `LD_LIBRARY_PATH`、`PATH`、`PYTHONHOME`、`XDG_DATA_DIRS` 等環境變數，避免動態函式庫衝突導致偵測或啟動失敗。
- **Linux 桌面端版本偵測誤拉起 GUI 與路徑漏檢**：Claude Desktop、OpenCode Desktop、DeepSeek Harness Desktop、StepCode、WorkBuddy 與 ZCode 在 Linux 下改為讀取應用程式中繼資料（`package.json`、`app.asar`、路徑或系統套件資訊）而不執行 Electron GUI 主程式；同時補齊 `.desktop`（含 Flatpak / Snap 啟動項目）與 AppImage 掃描，並修復 OpenCode CLI 誤選桌面端主程式、Copilot CLI 未略過符號連結 shim 以及 Snap 版 VS Code 無法識別的問題。

## 優化

- **Unix 工具鏈路徑優先級與 Linux 桌面端對齊**：GUI 啟動繼承的系統基礎 `PATH` 不再遮蔽登入 Shell 與版本管理器目錄，版本目錄改依自然版本號排序並支援解析 NVM 預設別名；補充 Linuxbrew、Nix、Flatpak、Snap、Yarn、Deno 與 XDG 路徑，並在帳號切換模組中補齊 Linux 下 Antigravity Desktop、Claude Desktop、Windsurf / Devin 與 `XDG_CONFIG_HOME` 的偵測及重啟支援。
- **多 Agent 環境變數與失效 Shim 回退**：支援從登入 Shell 同步並展開 `~/` 的各用戶端設定目錄環境變數（新增 Claude Code 的 `CLAUDE_CONFIG_DIR` 與 OpenCode 的 `OPENCODE_CONFIG_DIR`），並在 CLI 存在多個安裝入口且首選為失效 shim 時自動回退至可正常執行的安裝。
- **專項用戶端路徑相容**：補齊 Claude Code 本機目錄（`~/.claude/local`）、Hermes 虛擬環境與 pipx 目錄、OMP 的 `.yaml` 設定與自訂 `BUN_INSTALL`、DeepSeek Harness 多 profile 回退、Kimi Code 舊目錄（`~/.kimi`）、WorkBuddy 舊版 `models.json`、VS Code Insiders 與 Linux Flatpak 設定目錄，以及 Unix 下排除無關 Python `pi` 套件的誤識別。
