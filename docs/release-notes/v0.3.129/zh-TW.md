- 關於軟體，如果您有任何問題或建議，請透過 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 回饋，我們會盡快處理。

## 修復

- **原生 ACP 用戶端工具呼叫與長對話請求**：修復 macOS 下本機 MCP 通訊端因繼承非阻塞模式導致的工具訊框遺失或 HTTP 502，避免用戶端宣告的 `toolSummary` 參數與官方 Antigravity CLI 衝突，並相容 CPA 注入的佔位 `thought_signature` 歷史校驗。工具結果回傳後若出現空回覆會自動嘗試一次有界續答；ACP 請求本文與提示詞上限由 1 MiB 提升至 16 MiB（回應上限維持 1 MiB）。
- **OpenCode 模型上下文與輸出上限**：OpenCode 現已合併 CPA 執行期上下文視窗與外部模型能力目錄，並在 `opencode.json` 中寫入 `limit.context`（缺失時預設 `500000`）與 `limit.output`（預設 `128000` 且不超過生效上下文），同時保留既有正數設定，避免自訂模型過早觸發上下文壓縮。
- **巴西葡萄牙語（pt-BR）介面文案溢位**：縮短使用紀錄、價格統計、資料管理、版本更新、快速設定與憑證搜尋等處過長的 pt-BR 文案，避免窄欄重疊或按鈕文字截斷。

## 優化

- **內建 CPA 核心更新**：將內建打包的 CLIProxyAPI 核心從 `8.1.12` 更新至 `8.1.13`。
- **配額頁依提供商與外掛分標籤篩選**：配額頁與憑證管理頁現共用統一的提供商膠囊篩選列，不再將所有外掛憑證合併至單一外掛標籤，而是為每個內建提供商與外掛單獨顯示圖示與計數；再次點擊目前選取的標籤可回到「全部」。

## 新增

- **StepCode 用戶端整合與用量統計**：在代理用戶端中新增 StepCode，支援設定寫入與中斷還原（桌面應用程式自動偵測支援 Windows 與 macOS，套用設定後請重新啟動 StepCode 並開啟新會話）；同時於「Agent 用量」支援匯入本機 StepCode 會話日誌並依模型去重統計。
- **原生 ACP 支援 Antigravity 提示詞規則**：建立原生 ACP 會話時，可將已設定的 `oauth.providers.antigravity.sensitive-words`、`sensitive-words-replace` 與 `sensitive-patterns-replace` 規則套用於系統／開發者指令（預設關閉，不改寫使用者訊息、工具描述與工具回傳結果）。
