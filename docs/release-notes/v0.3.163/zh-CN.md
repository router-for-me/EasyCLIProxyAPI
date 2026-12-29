- 关于软件，如果您有任何问题或建议，请通过 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 反馈，我们会尽快处理。

## 修复

- **高负载与后台运行时的用量采集可靠性**：修复高负载、网络抖动或系统后台节流导致用量记录漏采的问题；macOS 采集期间自动保持防节流活跃状态，队列拉取与入库失败时自动重试，并在切换目标或退出前安全落盘已拉取消息。

## 优化

- 内置 CPA 内核更新至 `8.1.40`。
- **用量队列导入性能**：减少队列消息解析开销并缩短 SQLite 写锁占用时间，降低高频导入用量数据时的资源占用与锁竞争。
- **用量队列保留时长默认值**：内置 CPA 的默认 `redis-usage-queue-retention-seconds` 从 `60` 秒提高至 `3600` 秒，并自动保留本地配置值以避免遗漏时回退；在可视化配置中，设为 `0` 时按内核默认值 `60` 秒显示。

## 新增

- **Antigravity 2.43.0 与 2.43.1 隔离副本支持**：新增对 Antigravity `2.43.0` 和 `2.43.1` 隔离副本构建的支持，覆盖 Windows 与 macOS（Apple Silicon 及 Intel），并包含 Windows 桌面辅助组件的校验与打包。
