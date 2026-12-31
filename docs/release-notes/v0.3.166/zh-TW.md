- 關於軟體，如果您有任何問題或建議，請透過 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 回饋，我們會盡快處理。

## 修復

- 修正手動更新時進度可能倒退、待安裝版本顯示不正確的問題。手動安裝核心成功後，即使核心重新啟動失敗，下次啟動也不會再安裝先前排程的核心。

## 優化

- 手動更新優先於背景檢查和下載。已儲存的更新會保留，正在進行的安裝不會中斷。
- 內建 CPA 核心更新至 8.1.43。

## 新增

- **z.ai Coding Plan 新連線預設使用 Codex Responses。** GLM-5.2、GLM-5.3（含 Flash 和 FlashX）及 GLM-5.4 在 Codex 中可選擇七種思考等級，預設為 `max`。實際推理強度依模型而定。
- 舊版 Chat Completions 連線仍可使用，但部分思考等級可能無法選用。使用舊版連線時，進入「API 接入」會看到提示，可在「z.ai Coding Plan」下重新新增 API Key，驗證後刪除舊項目。
- **Antigravity CLI（agy）支援多模型。** 在「智慧代理設定」中選擇預設模型並套用設定，啟動後可用 `/model` 切換目前 API Key 可用的模型。
- 設定後可複製 PowerShell 或 Bash / Zsh 啟動指令，在專案目錄的終端機執行。複製的指令包含完整 API Key，請勿分享。
