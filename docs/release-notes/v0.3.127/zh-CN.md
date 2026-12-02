- 关于软件，如果您有任何问题或建议，请通过 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 反馈，我们会尽快处理。

## 修复

- **社区排行榜状态同步与统计补全**：修复新增用量或定时上传后顶栏数值未及时更新、与「参榜与同步管理」抽屉不一致的问题；汇总日快照时在 `model` 缺失或为 `unknown` 时自动回退至 `response_model`，避免漏计。同时修正榜单预热（`leaderboard_unavailable`）时的提示文案，并保证手动刷新在云端榜单失败时不会丢弃已更新的本地状态。
- **凭证文件页面额度排版**：修复窄容器下额度列表列宽切换与单条信息占宽异常；无百分比的纯信息条目不再显示空进度条和占位符，并取消明细文本截断，避免长内容被遮挡。

## 优化

- **社区排行榜显示与同步体验**：顶栏明确标注「UTC 今日」并在管理抽屉补充云端官方目录过滤与更新延迟说明；Token 与请求数单位统一为 `K / M / B / T`；恢复榜单参与者旁边的上报管理端图标并更新样式；优化并发查询合并、限流 `Retry-After` 避让，并支持临时停用席位通过手动上传探测恢复。
- **Antigravity 副本重建保护**：独立 Antigravity CPA 副本正在运行时禁用并拦截重建，防止覆盖运行中的文件；在 macOS 上打开副本目录时会在 Finder 中直接定位应用包。

## 新增

- **macOS Apple Silicon 支持构建独立 Antigravity CPA 副本**：在「智能体 → Antigravity管理」新增 macOS Apple Silicon 一键构建支持，适配已安装的 Antigravity `2.35.1`、`2.35.2` 与 `2.36.0`，自动完成校验组装、补丁注入与本地签名校验（暂不支持 Intel macOS）。
