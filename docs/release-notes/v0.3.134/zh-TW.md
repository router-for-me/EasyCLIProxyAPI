- 關於軟體，如果您有任何問題或建議，請透過 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 回饋，我們會盡快處理。

## 修復

- **修復獨立 WebUI 在 `systemd` 等行程管理器下自更新失敗的問題**：Linux 與 macOS 版獨立 WebUI（`ecpa-web`）自更新改為原地原子替換並透過同 PID `execve` 熱重載，替換前執行 `--version` 預檢，啟動或驗收失敗時自動回滾；服務狀態維持 `active (running)` 且日誌不中斷，不再被 `systemd` 預設的 `KillMode=control-group` 終止更新行程（升級至 `v0.3.134` 及之後生效；先前臨時改用 `KillMode=process` 的使用者升級後可恢復預設設定）。同時會在唯讀安裝目錄下於檢查更新階段提前提示，並更新官方 `systemd` 服務範本以預設將 `/opt/ecpa` 加入 `ReadWritePaths`。
- **修復 Linux 包裝腳本用戶端識別與桌面應用重啟定位**：現可正確跟隨包裝腳本識別 VS Code 與 DeepSeek Harness CLI 安裝路徑，改善 Linux 桌面應用停止與帳號切換的行程比對，並修復 macOS 帳號切換重啟 `.app` 應用時的啟動定位。

## 新增

- **Linux 支援 Codex Desktop 偵測與生命週期管理**：桌面版在 Linux 下現可偵測 Codex Desktop（涵蓋 `.desktop` 捷徑、AppImage、Flatpak、Nix 及常見安裝目錄，並自動排除瀏覽器 WebApp 捷徑），支援讀取版本、從面板重啟以及在帳號切換後自動定位並重啟用戶端。

## 優化

- **內建 CPA 核心更新**：將內建打包的 CLIProxyAPI 核心從 `8.1.16` 更新至 `8.1.17`。
