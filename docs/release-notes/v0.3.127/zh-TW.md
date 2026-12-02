- 關於軟體，如果您有任何問題或建議，請透過 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 回饋，我們會盡快處理。

## 修復

- **社區排行榜狀態同步與統計補全**：修復新增用量或定時上傳後頂欄數值未即時更新、與「參榜與同步管理」抽屜不一致的問題；彙總日快照時在 `model` 缺失或為 `unknown` 時自動回退至 `response_model`，避免漏計。同時修正榜單預熱（`leaderboard_unavailable`）時的提示文案，並確保手動重新整理在雲端榜單失敗時不會丟棄已更新的本機狀態。
- **憑證檔案頁面額度排版**：修復窄容器下額度清單欄寬切換與單條資訊佔寬異常；無百分比的純資訊條目不再顯示空進度條與佔位符，並取消明細文字截斷，避免長內容被遮擋。

## 優化

- **社區排行榜顯示與同步體驗**：頂欄明確標註「UTC 今日」並在管理抽屜補充雲端官方目錄過濾與更新延遲說明；Token 與請求數單位統一為 `K / M / B / T`；恢復榜單參與者旁的上報管理端圖示並更新樣式；優化並發查詢合併、限流 `Retry-After` 避讓，並支援暫時停用席位透過手動上傳探測恢復。
- **Antigravity 副本重建保護**：獨立 Antigravity CPA 副本正在執行時停用並攔截重建，防止覆蓋執行中的檔案；在 macOS 上開啟副本目錄時會在 Finder 中直接定位應用程式套件。

## 新增

- **macOS Apple Silicon 支援建置獨立 Antigravity CPA 副本**：在「智能體 → Antigravity管理」新增 macOS Apple Silicon 一鍵建置支援，適配已安裝的 Antigravity `2.35.1`、`2.35.2` 與 `2.36.0`，自動完成校驗組裝、修補注入與本機簽章驗證（暫不支援 Intel macOS）。
