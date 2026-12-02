- 關於軟體，如果您有任何問題或建議，請透過 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 回饋，我們會盡快處理。

## 修復

- **側邊欄內建 CPA 連接埠顯示**：移除內建 CPA 運行狀態與連接埠角標中連接埠號前多餘的冒號（`:`），直接顯示連接埠號。
- **社群排行榜管理端圖示與去重**：修復同一參與者同時存在 `easy-cliproxyapi` 與 `ecpa` 識別碼時重複顯示 EasyCLIProxyAPI 圖示的問題，並將 EasyCLIProxyAPI 圖示替換為清晰的向量 SVG，同時統一管理端徽標的尺寸與對齊表現。

## 優化

- **內建 CPA 核心更新**：將內建打包的 CLIProxyAPI 核心從 `8.1.11` 更新至 `8.1.12`。
- **獨立 WebUI 智慧體頁面精簡**：移除獨立 WebUI 模式下智慧體設定頁及新手模式各用戶端底部的無頭 WebUI 伺服器端 CLI 設定同步提示橫幅，使介面更簡潔。
