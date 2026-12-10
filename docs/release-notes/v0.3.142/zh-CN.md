- 关于软件，如果您有任何问题或建议，请通过 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 反馈，我们会尽快处理。

## 修复

- **修复连接外部 CPA 时 Pi 插件管理报错的问题**：在外部 CPA 模式下现可正常检查更新、安装、更新、修复和卸载 Pi 提供商插件，并写入当前外部 CPA 地址与所选 API 密钥。
- **修复 Pi 旧 `auth.json` 凭据冲突导致请求鉴权失败的问题**：状态检测现会识别 `auth.json` 中与当前配置不一致的 `cliproxyapi`（或自定义 `providerId`）凭据，并兼容 `baseUrl` 末尾斜杠；应用配置、修复或写入基础模板时会自动清除冲突条目（保留其他提供商凭据）并清理模型缓存。
- **修复 Pi 自定义配置目录未传递与插件报错信息丢失的问题**：设置自定义 Pi 配置目录时，插件包操作与启动 Pi CLI 均会传递 `PI_CODING_AGENT_DIR`；插件操作回滚失败时保留底层错误原因，安装与修复过程中应用按钮也会正常显示加载状态。

## 优化

- **优化从软件启动 Pi CLI 时的环境变量隔离**：当检测到 Pi 已通过本软件完成配置时，启动终端时会自动清理子进程中的 `CLIPROXYAPI_API_KEY` 和 `CLIPROXYAPI_BASE_URL`（兼容 Windows Terminal），避免宿主机残留的旧环境变量覆盖 `cliproxyapi.json`；未接入配置时保持原有环境变量不变。
