- 关于软件，如果您有任何问题或建议，请通过 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 反馈，我们会尽快处理。

## 修复

- **侧边栏内置 CPA 端口显示**：移除内置 CPA 运行状态与端口角标中端口号前多余的冒号（`:`），直接展示端口号。
- **社区排行榜管理端图标与去重**：修复同一参与者同时存在 `easy-cliproxyapi` 与 `ecpa` 标识时重复显示 EasyCLIProxyAPI 图标的问题，并将 EasyCLIProxyAPI 图标替换为清晰的矢量 SVG，同时统一管理端徽标的尺寸与对齐表现。

## 优化

- **内置 CPA 内核更新**：将内置打包的 CLIProxyAPI 内核从 `8.1.11` 更新至 `8.1.12`。
- **独立 WebUI 智能体页面精简**：移除独立 WebUI 模式下智能体配置页及新手模式各客户端底部的「无头 WebUI 模式下已同步服务端 CLI 配置文件」提示横幅，界面更清爽。
