- 关于软件，如果您有任何问题或建议，请通过 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 反馈，我们会尽快处理。

## 修复

- **Linux 登录 Shell 探测超时与缓存失效**：修复 Linux 下交互式登录 Shell 探测在关联终端时被作业控制信号挂起并永久缓存空结果的问题；现改用独立会话执行、放宽超时至 10 秒并支持多种回退方式，手动刷新检测时会自动重试失效缓存。
- **Linux AppImage 环境污染宿主机客户端**：在 Linux AppImage 环境下探测或启动外部客户端与终端时，自动清理挂载目录注入的 `LD_LIBRARY_PATH`、`PATH`、`PYTHONHOME`、`XDG_DATA_DIRS` 等环境变量，避免动态库冲突导致检测或启动失败。
- **Linux 桌面端版本检测误拉起 GUI 与路径漏检**：Claude Desktop、OpenCode Desktop、DeepSeek Harness Desktop、StepCode、WorkBuddy 与 ZCode 在 Linux 下改为读取应用元数据（`package.json`、`app.asar`、路径或系统包信息）而不执行 Electron GUI 主程序；同时补齐 `.desktop`（含 Flatpak / Snap 启动项）与 AppImage 扫描，并修复 OpenCode CLI 误选桌面端主程序、Copilot CLI 未跳过符号链接 shim 以及 Snap 版 VS Code 无法识别的问题。

## 优化

- **Unix 工具链路径优先级与 Linux 桌面端对齐**：GUI 启动继承的系统基础 `PATH` 不再遮蔽登录 Shell 与版本管理器目录，版本目录改按自然版本号排序并支持解析 NVM 默认别名；补充 Linuxbrew、Nix、Flatpak、Snap、Yarn、Deno 与 XDG 路径，并在账号切换模块中补齐 Linux 下 Antigravity Desktop、Claude Desktop、Windsurf / Devin 与 `XDG_CONFIG_HOME` 的检测及重启支持。
- **多 Agent 环境变量与失效 Shim 回退**：支持从登录 Shell 同步并展开 `~/` 的各客户端配置目录环境变量（新增 Claude Code 的 `CLAUDE_CONFIG_DIR` 与 OpenCode 的 `OPENCODE_CONFIG_DIR`），并在 CLI 存在多个安装入口且首选为失效 shim 时自动回退到可正常运行的安装。
- **专项客户端路径兼容**：补齐 Claude Code 本地目录（`~/.claude/local`）、Hermes 虚拟环境与 pipx 目录、OMP 的 `.yaml` 配置与自定义 `BUN_INSTALL`、DeepSeek Harness 多 profile 回退、Kimi Code 旧目录（`~/.kimi`）、WorkBuddy 旧版 `models.json`、VS Code Insiders 与 Linux Flatpak 配置目录，以及 Unix 下排除无关 Python `pi` 包的误识别。
