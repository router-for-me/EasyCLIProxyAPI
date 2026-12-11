- 關於軟體，如果您有任何問題或建議，請透過 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 回饋，我們會盡快處理。

## 修復

- **修復 Agent 用量統計中 Antigravity 模型顯示為 `MODEL_*` 內部列舉的問題**：現會識別並過濾 Antigravity 內部模型列舉（`MODEL_*`），優先從原生對話資料庫解析實際模型名稱，並對已包含 `MODEL_*` 記錄的本機 Antigravity 統計檔案自動觸發重新掃描。

## 新增

- **「服務與連線」新增核心管理金鑰設定**：在「快捷設定 → 服務與存取 → 服務與連線」中新增「核心管理金鑰」（`management.secret-key`）設定項，支援遮罩預覽、按需檢視與複製、隨機產生安全金鑰及修改儲存（同時支援本機內建與外部遠端 CPA 執行個體，並對舊版預設金鑰 `123456` 提供一鍵替換提示）。
