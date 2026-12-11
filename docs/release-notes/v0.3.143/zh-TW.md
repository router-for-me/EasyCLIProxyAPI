- 關於軟體，如果您有任何問題或建議，請透過 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 回饋，我們會盡快處理。

## 修復

- **修復 Codex 會話列表未優先顯示已儲存名稱的問題**：當會話同時存在已儲存名稱與原始標題時，現優先顯示已儲存的會話名稱，未設定時再回退顯示原始標題。
- **修復同步 Codex 歷史會話後附屬側邊聊天誤入主側邊欄的問題**：會話同步現不再將依附於父對話的側邊聊天回填至本地主目錄快取，並自動清理先前誤填的本地目錄條目；側邊聊天本身的提供商設定仍會正常同步，原有父子關聯、對話紀錄與遠端目錄條目保持不變。
- **修復 Agent 用量統計遺漏 Orca 中 Antigravity 會話的問題**：現支援在 macOS、Linux 與 Windows 下掃描 Orca 標準使用者資料目錄中 `agy-sessions` 槽位內的 Antigravity 會話日誌並計入用量統計（不含 Windows 跨磁碟機回退路徑）。
