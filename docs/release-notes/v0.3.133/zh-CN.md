- 关于软件，如果您有任何问题或建议，请通过 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 反馈，我们会尽快处理。

## 修复

- **独立 WebUI 移除 `--no-auth` 免密模式以防范 DNS 重绑定**：出于安全考虑，独立 WebUI（`ecpa-web`）现已移除 `--no-auth` 参数与 `ECPA_WEB_NO_AUTH` 环境变量并始终启用登录鉴权；原使用免密模式启动的脚本需移除对应参数，改用首次启动自动生成的登录密码，或通过 `--password <密码>` / `ECPA_WEB_PASSWORD` 在启动时设置或重置密码（变更后旧会话立即失效，空白密码将被拒绝）。
- **macOS / Linux 停止 DeepSeek Harness 进程组更稳定**：改为直接向目标进程组发送终止信号并忽略已退出进程，避免依赖外部 `kill` 命令或竞态退出导致停止失败。

## 优化

- **精简使用记录请求明细的模型列显示**：移除请求明细表格、悬浮提示及详情抽屉中冗余的“模型不一致”文字提示，仍保留实际响应模型名称的展示。
- **内置 CPA 内核更新**：将内置打包的 CLIProxyAPI 内核从 `8.1.15` 更新至 `8.1.16`。
