- 關於軟體，如果您有任何問題或建議，請透過 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 回饋，我們會盡快處理。

## 修復

- **修復 ACP 橋接重啟或同步模型後遺失路由優先級與權重**：更新內建 ACP 渠道（`ecpa-antigravity-acp`）時改為原地合併設定，同時相容 v8 與舊版 `config.yaml`，保留既有的優先級、權重、自訂欄位及清單位置；啟動還原遇到帳號暫未就緒時僅標記停用並清空模型清單，不再刪除條目導致路由設定遺失（手動關閉橋接時仍會移除條目）。
- **修復獨立 WebUI 缺少網站圖示與主畫面圖示的問題**：補齊內建 `favicon` 與行動端觸控圖示資源並允許未登入狀態下直接載入，使瀏覽器分頁與加入主畫面時正常顯示應用程式圖示。

## 新增

- **新增「全域 GitHub 權杖」設定卡片並統一 GitHub API 驗證**：在「設定 → 服務與存取」新增「全域 GitHub 權杖」卡片，並同步強化「設定管理 → 伺服器」中的同設定項，支援顯示／隱藏切換與一鍵跳轉 GitHub 建立無需勾選任何權限的個人存取權杖；外掛商店、面板更新、CPA 核心版本清單、Codex 模型目錄及敏感詞雲端匯入現統一共用 `server.github-token`（優先於 `GITHUB_TOKEN` 環境變數，且僅傳送至 `https://api.github.com`），降低匿名每小時 60 次限流的報錯機率。
