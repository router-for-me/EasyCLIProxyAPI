- 關於軟體，如果您有任何問題或建議，請透過 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 回饋，我們會盡快處理。

## 修復

- **修復 Antigravity CLI 1.5.26 下 ACP 客戶端工具呼叫全部失敗（HTTP 502）的問題**：適配 1.5.26 預設透過 `call_mcp_tool` 懶載入 MCP 工具的變更，在權限校驗中識別並放行指向 `api_client` 且屬於目前工作階段已宣告工具的 `call_mcp_tool`（及帶 `Run ` 前綴的工具標題），同時在建立帶工具工作階段時請求對 `api_client` 啟用 eager schema 載入，避免多餘的 schema 讀取往返；未宣告工具與其他 MCP 服務仍嚴格拒絕。
- **修復 ACP 橋接主動拒絕工具權限後誤觸發帳號池冷卻（HTTP 429）的問題**：當本輪因橋接器自身拒絕不允許的工具權限請求而回傳空結果或提前中止時，不再將其視為可重試的上游故障，不觸發跨帳號重放，也不對健康帳號記錄冷卻。
