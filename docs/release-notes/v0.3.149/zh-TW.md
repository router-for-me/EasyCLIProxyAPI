- 關於軟體，如果您有任何問題或建議，請透過 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 回饋，我們會盡快處理。

## 新增

- **「Antigravity 管理」支援高於最低版本的新版本原版建置隔離副本**：不再受限於固定版本白名單，只要原版 Antigravity 達到最低版本要求（Windows 與 macOS Apple Silicon 為 `v2.35.1`，macOS Intel 為 `v2.36.0`），即可嘗試一鍵建置隔離副本；建置時會自動匹配最新相容修補並在寫入前完成伺服器端二進位結構校驗（Windows 已收錄版本仍校驗 SHA-256，新版本略過固定摘要校驗但保留目錄完整性檢查）。

## 優化

- **優化「Antigravity 管理」來源狀態與建置按鈕互動**：來源狀態改為直接顯示偵測到的版本號及最低版本要求，不再羅列固定版本清單；當平台不支援或隔離副本正在執行時，頂部「一鍵建置副本」按鈕也會同步停用。
