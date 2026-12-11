- 关于软件，如果您有任何问题或建议，请通过 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 反馈，我们会尽快处理。

## 修复

- **修复 Agent 用量统计中 Antigravity 模型显示为 `MODEL_*` 内部枚举的问题**：现会识别并过滤 Antigravity 内部模型枚举（`MODEL_*`），优先从原生对话数据库解析实际模型名称，并对已包含 `MODEL_*` 记录的本地 Antigravity 统计文件自动触发重新扫描。

## 新增

- **「服务与连接」新增内核管理密钥设置**：在「快捷配置 → 服务与访问 → 服务与连接」中新增「内核管理密钥」（`management.secret-key`）设置项，支持脱敏预览、按需查看与复制、随机生成安全密钥及修改保存（同时支持本地内置与外部远程 CPA 实例，并对旧版默认密钥 `123456` 提供一键替换提示）。
