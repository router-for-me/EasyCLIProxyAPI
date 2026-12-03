- 關於軟體，如果您有任何問題或建議，請透過 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 回饋，我們會盡快處理。

## 修復

- **獨立 WebUI 外掛頁面連線與模型讀取失敗**：為獨立 WebUI 補齊已登入工作階段下的本機 CPA API 代理（`/v1/*`、`/v1beta/*`、`/openai/v1/*`、`/backend-api/codex/*` 與 `/healthz`），透傳用戶端 API Key 驗證標頭並避免未符合路由回退傳回前端 HTML；同時改為串流轉發回應（移除 60 秒總逾時並停用 SSE 緩衝），完善外掛頁自動驗證引導（寫入 `apiBase`、相容同源 `credentials: 'omit'` 請求）與本機重新導向改寫，修復外掛讀取模型清單報錯、401 驗證失敗及串流/長耗時請求中斷問題。
- **區域網路 HTTP 存取 WebUI 時複製失敗**：在非 HTTPS 區域網路位址或非同步剪貼簿受限環境下，全站複製操作（含首頁「連線到 CPA」、憑證與額度、設定管理、OAuth、外掛與用量記錄等頁面）現統一回退至相容剪貼簿方案並在對話框內維持焦點，修復點擊複製提示失敗的問題。

## 優化

- **內建 CPA 核心更新**：將內建打包的 CLIProxyAPI 核心從 `8.1.13` 更新至 `8.1.14`。
