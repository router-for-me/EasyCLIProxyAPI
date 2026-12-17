- 關於軟體，如果您有任何問題或建議，請透過 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 回饋，我們會盡快處理。

## 新增

- **「Antigravity 管理」適配原版 `v2.41.1` 隔離副本建置**：新增 Windows x64 與 macOS Apple Silicon 平台的 `v2.41.1` 伺服器補丁支援；Windows 端同時相容 `v2.40.0` 及以上版本原版目錄中的 `agy-desktop-helper.exe` 與 `agy-desktop-rtc.exe`，目錄校驗不再誤報異常，建置隔離副本時也會自動複製這兩個輔助程式。

## 修復

- **修復「Antigravity 管理」原版安裝校驗失敗時提示不準確的問題**：當原版版本符合要求但檔案校驗未通過時，不再誤報版本不相容，改為直接顯示檔案校驗失敗與具體錯誤訊息；無法建置時來源徽章同步顯示警告狀態，並在「原版來源」設定卡片中行內顯示原因。
