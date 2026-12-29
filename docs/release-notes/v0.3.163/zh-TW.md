- 關於軟體，如果您有任何問題或建議，請透過 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 回饋，我們會盡快處理。

## 修復

- **高負載與背景執行時的用量採集可靠性**：修復高負載、網路波動或系統背景節流導致用量記錄漏採的問題；macOS 採集期間自動維持防節流活躍狀態，佇列拉取與寫入失敗時自動重試，並在切換目標或退出前安全落盤已拉取訊息。

## 優化

- 內建 CPA 核心更新至 `8.1.40`。
- **用量佇列匯入效能**：減少佇列訊息解析開銷並縮短 SQLite 寫入鎖定時間，降低高頻匯入用量資料時的資源佔用與鎖競爭。
- **用量佇列保留時長預設值**：內建 CPA 的預設 `redis-usage-queue-retention-seconds` 由 `60` 秒提高至 `3600` 秒，並自動保留本機設定值以避免遺漏時回退；在視覺化設定中，設為 `0` 時按核心預設值 `60` 秒顯示。

## 新增

- **Antigravity 2.43.0 與 2.43.1 隔離副本支援**：新增對 Antigravity `2.43.0` 與 `2.43.1` 隔離副本建置的支援，涵蓋 Windows 與 macOS（Apple Silicon 及 Intel），並包含 Windows 桌面輔助元件的校驗與打包。
