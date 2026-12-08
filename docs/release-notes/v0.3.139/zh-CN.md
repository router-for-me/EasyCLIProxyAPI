- 关于软件，如果您有任何问题或建议，请通过 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 反馈，我们会尽快处理。

## 修复

- **修复 ACP 桥接重启或同步模型后丢失路由优先级与权重**：更新内置 ACP 渠道（`ecpa-antigravity-acp`）时改为原地合并配置，同时兼容 v8 与旧版 `config.yaml`，保留既有优先级、权重、自定义字段及列表位置；启动恢复遇到账号暂未就绪时仅标记禁用并清空模型列表，不再删除条目导致路由设置丢失（手动关闭桥接时仍会移除条目）。
- **修复独立 WebUI 缺失网站图标与主屏幕图标的问题**：补充内置 `favicon` 与移动端触控图标资源并允许未登录状态下直接加载，使浏览器标签页和添加到主屏幕时正常显示应用图标。

## 新增

- **新增「全局 GitHub 令牌」设置卡片并统一 GitHub API 认证**：在「设置 → 服务与访问」新增「全局 GitHub 令牌」卡片，并同步增强「配置管理 → 服务器」中的同配置项，支持显隐切换与一键跳转 GitHub 创建无需勾选任何权限的个人访问令牌；插件商店、面板更新、CPA 内核版本列表、Codex 模型目录及敏感词云端导入现统一复用 `server.github-token`（优先于 `GITHUB_TOKEN` 环境变量，且仅向 `https://api.github.com` 发送），减少匿名 60 次/小时的限流报错。
