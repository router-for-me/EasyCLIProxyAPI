- 关于软件，如果您有任何问题或建议，请通过 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 反馈，我们会尽快处理。

## 修复

- **独立 WebUI 插件页面连接与模型读取失败**：为独立 WebUI 补齐已登录会话下的本地 CPA API 代理（`/v1/*`、`/v1beta/*`、`/openai/v1/*`、`/backend-api/codex/*` 与 `/healthz`），透传客户端 API Key 鉴权头并避免未匹配接口回退返回前端 HTML；同时改为流式转发响应（移除 60 秒总超时并关闭 SSE 缓冲），完善插件页自动鉴权引导（写入 `apiBase`、兼容同源 `credentials: 'omit'` 请求）与本地重定向改写，修复插件拉取模型列表报错、401 鉴权失败及流式/长耗时请求中断问题。
- **局域网 HTTP 访问 WebUI 时复制失败**：在非 HTTPS 局域网地址或异步剪贴板受限环境下，全站复制操作（含首页「连接到 CPA」、凭证与额度、配置管理、OAuth、插件与用量记录等页面）现统一回退到兼容剪贴板方案并在弹窗内保持焦点，修复点击复制提示失败的问题。

## 优化

- **内置 CPA 内核更新**：将内置打包的 CLIProxyAPI 内核从 `8.1.13` 更新至 `8.1.14`。
