- 关于软件，如果您有任何问题或建议，请通过 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 反馈，我们会尽快处理。

## 修复

- 修复 Windows 智能体探测可能误命中 `Microsoft\WindowsApps` 占位程序、VS Code `copilot-shim`、Python `Scripts\pi.exe` 或直接探测 OpenCode 桌面端主程序的问题，并在命中桌面端目录时优先解析内置 `opencode-cli.exe`。

## 优化

- **通用 CLI 路径扫描增强**：新增对 mise、asdf、n、nvm、fnm（含 Windows 默认别名目录）、Scoop、Yarn、pnpm、Go 与 Python 用户目录的自动扫描；macOS 与 Linux 桌面启动时自动补齐登录 Shell 的 `PATH`，Windows 注册表 `PATH` 支持递归展开嵌套环境变量，减少已安装工具的漏检。
- **多智能体专属路径与配置目录补齐**：补齐 Claude Code、Codex（Windows 独立安装包）、OpenCode（支持 `OPENCODE_INSTALL_DIR` 与 `XDG_BIN_DIR`）、Antigravity CLI（`~/.gemini/bin`）、VS Code Copilot（标准应用目录兜底）、Kimi Code、Grok Build、Pi 的常见安装位置，并支持 Oh My Pi 的 profile 配置目录。
- **Claude Desktop 跨平台识别增强**：Windows 支持 Squirrel 安装目录、Program Files、注册表项、MSIX/AppX 包与数据目录识别；Linux 支持基于数据目录识别并在 Flatpak 沙箱下自动回退至宿主 `~/.config`。
