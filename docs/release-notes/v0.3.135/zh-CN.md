- 关于软件，如果您有任何问题或建议，请通过 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 反馈，我们会尽快处理。

## 修复

- **强化 Codex 会话同步与修复对压缩 Rollout 及历史偏移的兼容**：Codex 会话扫描、上下文编辑与元数据修复现支持 Zstd 压缩的 `.jsonl.zst` 会话文件，并在写入 SQLite `threads.rollout_path` 时保持逻辑 `.jsonl` 路径映射；重写会话时同步修正 `thread_history` 历史投影库的字节偏移并遵守写入锁与备份保护，避免并发或压缩会话引发的同步异常。
- **本地 Agent 使用记录默认关闭自动同步**：未显式配置时，本地 Agent 使用记录的后台同步频率默认改为「不自动同步」；关闭状态下打开页面（含首次进入与清空历史后）不再自动触发扫描，需手动点击「立即同步」或顶栏刷新按钮（此前已手动保存过定时频率的配置不受影响）。

## 新增

- **StepCode 支持系统提示词编辑**：在「编程助手」的标准配置与内置配置中为 StepCode 开放系统提示词编辑器，自动将 `models.json` 中 `cpa-gui` 的 `baseUrl` 同步至本地提示词代理；重写时保留 StepCode 动态工作区、Skills、环境与目录片段并兼容 CRLF 换行，同时跳过压缩与提示词优化辅助请求。
- **Codex 托管提供方声明独立网页搜索支持**：配置 Codex 接入本地代理时，自动为 `model_providers.cpa-gui` 写入 `supports_standalone_web_search = true`，恢复原有配置时按备份准确还原。
- **本地 Agent 自动扫描开启提醒**：本地模式下若检测到仍开启了后台自动同步，会在页面顶部弹出一次性可关闭提醒（提供「关闭自动同步」与「前往设置」快捷操作），并在「Agent 使用记录 → Agent 使用记录存储」页常驻提示，建议改为手动同步或调大同步间隔以降低磁盘读写与 CPU 占用。

## 优化

- **前后端启动、查询与同步性能全面优化**：前端改为按需懒加载多语言词典、页面专属样式、CodeMirror 编辑器与二次元主题壁纸；后端新增用量统计 30 分钟聚合与索引查询、流式解析本地 Agent JSONL / Rollout 会话并并行增量同步，同时优化代理与更新的流式传输以及账号与配额缓存，整体响应更轻快。
