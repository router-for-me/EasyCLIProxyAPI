- 關於軟體，如果您有任何問題或建議，請透過 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 回饋，我們會盡快處理。

## 新增

- **Codex 額度重置支援選擇重置卡並自動清除冷卻**：在額度頁與憑證檔案頁重置 Codex 額度時，確認彈窗現支援選擇具體要消耗的重置卡並查看各自到期時間；服務端確認重置後會自動清除該憑證的冷卻狀態，若清除冷卻失敗會提示手動處理且不會重複消耗重置卡。

## 修復

- **修復 macOS 獨立 WebUI 自動更新與簽章問題**：macOS 獨立 WebUI 發行包現已進行程式碼簽章；啟用自動更新後，下載完成會自動重啟 WebUI 套用更新並保持執行中的核心不中斷（其他平台或更新仍在下次啟動時安裝），同時修復更新失敗時的回滾路徑識別，並避免在重啟參數中保存明文 `--password`。
- **修復設定檔監聽存取無關檔案的問題**：設定檔監聽改為依完整追蹤路徑精確比對變更事件，不再對監聽目錄中的無關檔案發起額外的檔案系統存取。
- **修復 Antigravity 隔離副本在 macOS 下的架構比對與本地 ZIP 失效問題**：建置副本時改為依原版 Antigravity 的架構自動比對對應 Electron 執行階段，並新增對 macOS Apple Silicon (ARM64) 版 Antigravity `2.42.0` 的支援；偵測到 Rosetta 執行或副本架構不符時會提示重建，手動指定的本地 Electron ZIP 失效時可自動回退復用已快取的執行階段，並支援一鍵恢復自動選擇。
- **修復 Codex OAuth 速度別名在 Responses 壓縮請求中失效的問題**：為未與 OpenAI 相容管道同名的 Codex OAuth 速度別名（`priority` / `ultrafast`）同步補充 Responses 壓縮協定比對規則，避免執行上下文壓縮時遺失 `service_tier` 覆蓋。

## 優化

- **憑證重新登入改用完整 OAuth 登入彈窗**：在憑證檔案頁與額度頁對 OAuth 憑證發起重新登入時，現彈出統一的 OAuth 登入彈窗，可直接查看和複製授權連結或裝置碼、貼上回調 URL（支援的提供商）或重新發起授權，在獨立 WebUI 等無法自動開啟本地瀏覽器的環境下也能順利完成重新授權。
- **內建 CPA 核心更新**：內建打包的 CLIProxyAPI 核心從 `8.1.32` 更新至 `8.1.35`。
