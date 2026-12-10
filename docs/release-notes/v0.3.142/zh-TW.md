- 關於軟體，如果您有任何問題或建議，請透過 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 回饋，我們會盡快處理。

## 修復

- **修復連接外部 CPA 時 Pi 外掛管理報錯的問題**：在外部 CPA 模式下現可正常檢查更新、安裝、更新、修復與解除安裝 Pi 供應商外掛，並寫入目前外部 CPA 位址與所選 API 金鑰。
- **修復 Pi 舊 `auth.json` 憑證衝突導致請求驗證失敗的問題**：狀態檢測現會識別 `auth.json` 中與目前設定不一致的 `cliproxyapi`（或自訂 `providerId`）憑證，並相容 `baseUrl` 末尾斜線；套用設定、修復或寫入基礎範本時會自動清除衝突項目（保留其他供應商憑證）並清理模型快取。
- **修復 Pi 自訂設定目錄未傳遞與外掛錯誤訊息遺失的問題**：設定自訂 Pi 設定目錄時，外掛套件操作與啟動 Pi CLI 均會傳遞 `PI_CODING_AGENT_DIR`；外掛操作回滾失敗時保留底層錯誤原因，安裝與修復過程中套用按鈕也會正常顯示載入狀態。

## 優化

- **優化從軟體啟動 Pi CLI 時的環境變數隔離**：當偵測到 Pi 已透過本軟體完成設定時，啟動終端機時會自動清理子程序中的 `CLIPROXYAPI_API_KEY` 與 `CLIPROXYAPI_BASE_URL`（相容 Windows Terminal），避免主機殘留的舊環境變數覆寫 `cliproxyapi.json`；未接入設定時維持原有環境變數不變。
