- 關於軟體，如果您有任何問題或建議，請透過 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 回饋，我們會盡快處理。

## 優化

- **獨立 WebUI 現在會說明無法升級的原因。** 如果「版本管理」偵測到新版，卻因安裝目錄或 `cpa-core` 子目錄無法寫入而未顯示「立即升級」，應用程式卡片會標示具體路徑，並區分目錄唯讀與執行帳號缺少寫入權限。應用程式自動更新受限時，仍可單獨設定核心更新。
- Linux 使用者可從提示直接開啟[權限疑難排解指南](https://github.com/router-for-me/EasyCLIProxyAPI/blob/main/docs/headless-webui.md#webui-update-permissions)，檢查目錄權限和 systemd 的 `ReadWritePaths`。修改服務設定後，請重新啟動服務並再次按一下「檢查更新」。
