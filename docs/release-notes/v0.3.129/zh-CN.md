- 关于软件，如果您有任何问题或建议，请通过 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 反馈，我们会尽快处理。

## 修复

- **原生 ACP 客户端工具调用与长对话请求**：修复 macOS 下本地 MCP 套接字因继承非阻塞模式导致的工具帧丢失或 HTTP 502，避免客户端声明的 `toolSummary` 参数与官方 Antigravity CLI 冲突，并兼容 CPA 注入的占位 `thought_signature` 历史校验。工具结果返回后若出现空回复会自动尝试一次有界续答；ACP 请求体与提示词上限由 1 MiB 提升至 16 MiB（响应上限保持 1 MiB）。
- **OpenCode 模型上下文与输出上限**：OpenCode 现已合并 CPA 运行时上下文窗口与外部模型能力目录，并在 `opencode.json` 中写入 `limit.context`（缺失时默认 `500000`）与 `limit.output`（默认 `128000` 且不超过生效上下文），同时保留已有正数配置，避免自定义模型过早触发上下文压缩。
- **巴西葡萄牙语（pt-BR）界面文案溢出**：缩短使用记录、价格统计、数据管理、版本更新、快速配置与凭证搜索等处过长的 pt-BR 文案，避免窄列重叠或按钮文字截断。

## 优化

- **内置 CPA 内核更新**：将内置打包的 CLIProxyAPI 内核从 `8.1.12` 更新至 `8.1.13`。
- **配额页按提供商与插件分标签筛选**：配额页与凭证管理页现共享统一的提供商胶囊筛选栏，不再将所有插件凭证合并到单一插件标签中，而是为每个内置提供商和插件单独展示图标与计数；再次点击当前选中标签可回到「全部」。

## 新增

- **StepCode 客户端集成与用量统计**：在智能体客户端中新增 StepCode，支持配置生成与断开恢复（桌面应用自动发现支持 Windows 与 macOS，应用配置后请重启 StepCode 并新建会话）；同时在「Agent 用量」中支持导入本地 StepCode 会话日志并按模型去重统计。
- **原生 ACP 支持 Antigravity 提示词规则**：新建原生 ACP 会话时，可将已配置的 `oauth.providers.antigravity.sensitive-words`、`sensitive-words-replace` 与 `sensitive-patterns-replace` 规则应用于系统/开发者指令（默认关闭，不改写用户消息、工具描述与工具返回结果）。
