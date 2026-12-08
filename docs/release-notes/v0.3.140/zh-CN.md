- 关于软件，如果您有任何问题或建议，请通过 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 反馈，我们会尽快处理。

## 修复

- **修复 Antigravity CLI 1.5.26 下 ACP 客户端工具调用全部失败（HTTP 502）的问题**：适配 1.5.26 默认通过 `call_mcp_tool` 懒加载 MCP 工具的变更，在权限校验中识别并放行指向 `api_client` 且属于当前会话已声明工具的 `call_mcp_tool`（及带 `Run ` 前缀的工具标题），同时在创建带工具会话时请求对 `api_client` 启用 eager schema 加载，避免多余的 schema 读取往返；未声明工具与其他 MCP 服务仍严格拒绝。
- **修复 ACP 桥接主动拒绝工具权限后误触发账号池冷却（HTTP 429）的问题**：当本轮因桥接器自身拒绝不允许的工具权限请求而返回空结果或提前中止时，不再将其视为可重试的上游故障，不触发跨账号重放，也不对健康账号记录冷却。
