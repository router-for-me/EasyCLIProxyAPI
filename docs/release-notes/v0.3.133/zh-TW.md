- 關於軟體，如果您有任何問題或建議，請透過 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 回饋，我們會盡快處理。

## 修復

- **獨立 WebUI 移除 `--no-auth` 免密模式以防範 DNS 重新繫結**：出於安全考量，獨立 WebUI（`ecpa-web`）現已移除 `--no-auth` 參數與 `ECPA_WEB_NO_AUTH` 環境變數並始終啟用登入驗證；原使用免密模式啟動的腳本需移除對應參數，改用首次啟動自動產生的登入密碼，或透過 `--password <密碼>` / `ECPA_WEB_PASSWORD` 在啟動時設定或重設密碼（變更後舊工作階段立即失效，空白密碼將被拒絕）。
- **macOS / Linux 停止 DeepSeek Harness 處理程序群組更穩定**：改為直接向目標處理程序群組傳送終止訊號並忽略已結束處理程序，避免依賴外部 `kill` 命令或競態退出導致停止失敗。

## 優化

- **精簡使用記錄請求明細的模型欄顯示**：移除請求明細表格、懸浮提示及詳情抽屜中多餘的「模型不一致」文字提示，仍保留實際回應模型名稱的顯示。
- **內建 CPA 核心更新**：將內建打包的 CLIProxyAPI 核心從 `8.1.15` 更新至 `8.1.16`。
