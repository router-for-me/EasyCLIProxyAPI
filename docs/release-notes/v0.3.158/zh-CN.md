- 关于软件，如果您有任何问题或建议，请通过 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 反馈，我们会尽快处理。

## 新增

- **Codex 额度重置支持选择重置卡并自动清除冷却**：在额度页与凭证文件页重置 Codex 额度时，确认弹窗现支持选择具体要消耗的重置卡并查看各自到期时间；服务端确认重置后会自动清除该凭证的冷却状态，若清除冷却失败会提示手动处理且不会重复消耗重置卡。

## 修复

- **修复 macOS 独立 WebUI 自动更新与签名问题**：macOS 独立 WebUI 发行包现已进行代码签名；启用自动更新后，下载完成会自动重启 WebUI 应用更新并保持正在运行的内核不中断（其他平台或更新仍在下次启动时安装），同时修复更新失败时的回滚路径识别，并避免在重启参数中保存明文 `--password`。
- **修复配置文件监听访问无关文件的问题**：配置文件监听改为按完整跟踪路径精确匹配变更事件，不再对监听目录中的无关文件发起额外的文件系统访问。
- **修复 Antigravity 隔离副本在 macOS 下的架构匹配与本地 ZIP 失效问题**：构建副本时改为按原版 Antigravity 的架构自动匹配对应 Electron 运行时，并新增对 macOS Apple Silicon (ARM64) 版 Antigravity `2.42.0` 的支持；检测到 Rosetta 运行或副本架构不匹配时会提示重建，手动指定的本地 Electron ZIP 失效时可自动回退复用已缓存的运行时，并支持一键恢复自动选择。
- **修复 Codex OAuth 速度别名在 Responses 压缩请求中失效的问题**：为未与 OpenAI 兼容渠道同名的 Codex OAuth 速度别名（`priority` / `ultrafast`）同步补充 Responses 压缩协议匹配规则，避免执行上下文压缩时丢失 `service_tier` 覆盖。

## 优化

- **凭证重新登录改用完整 OAuth 登录弹窗**：在凭证文件页与额度页对 OAuth 凭证发起重新登录时，现弹出统一的 OAuth 登录弹窗，可直接查看和复制授权链接或设备码、粘贴回调 URL（支持的提供商）或重新发起授权，在独立 WebUI 等无法自动打开本地浏览器的环境下也能顺利完成重授权。
- **内置 CPA 内核更新**：内置打包的 CLIProxyAPI 内核从 `8.1.32` 更新至 `8.1.35`。
