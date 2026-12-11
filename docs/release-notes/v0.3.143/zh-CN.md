- 关于软件，如果您有任何问题或建议，请通过 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 反馈，我们会尽快处理。

## 修复

- **修复 Codex 会话列表未优先显示已保存名称的问题**：当会话同时存在已保存名称与原始标题时，现优先展示已保存的会话名称，未设置时再回退显示原始标题。
- **修复同步 Codex 历史会话后附属侧边聊天误入主侧边栏的问题**：会话同步现不再将依附于父对话的侧边聊天回填至本地主目录缓存，并自动清理此前误填的本地目录条目；侧边聊天本身的提供商配置仍会正常同步，原有父子关联、对话记录与远程目录条目保持不变。
- **修复 Agent 用量统计遗漏 Orca 中 Antigravity 会话的问题**：现支持在 macOS、Linux 和 Windows 下扫描 Orca 标准用户数据目录中 `agy-sessions` 槽位内的 Antigravity 会话日志并计入用量统计（不含 Windows 跨盘符回退路径）。
