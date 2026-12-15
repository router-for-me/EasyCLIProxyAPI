- 关于软件，如果您有任何问题或建议，请通过 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 反馈，我们会尽快处理。

## 新增

- **「Antigravity 管理」支持高于最低版本的新版本原版构建隔离副本**：不再受限于固定版本白名单，只要原版 Antigravity 达到最低版本要求（Windows 与 macOS Apple Silicon 为 `v2.35.1`，macOS Intel 为 `v2.36.0`），即可尝试一键构建隔离副本；构建时会自动匹配最新兼容补丁并在写入前完成服务端二进制结构校验（Windows 已收录版本仍校验 SHA-256，新版本跳过固定摘要校验但保留目录完整性检查）。

## 优化

- **优化「Antigravity 管理」来源状态与构建按钮交互**：来源状态改为直接显示检测到的版本号及最低版本要求，不再罗列固定版本列表；当平台不受支持或隔离副本正在运行时，顶部「一键构建副本」按钮也会同步禁用。
