- 关于软件，如果您有任何问题或建议，请通过 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 反馈，我们会尽快处理。

## 修复

- **修复独立 WebUI 在 `systemd` 等进程管理器下自更新失败的问题**：Linux 与 macOS 版独立 WebUI（`ecpa-web`）自更新改为原地原子替换并通过同 PID `execve` 热重载，替换前执行 `--version` 预检，启动或验收失败时自动回滚；服务状态保持 `active (running)` 且日志不断流，不再被 `systemd` 默认的 `KillMode=control-group` 终止更新进程（升级到 `v0.3.134` 及之后生效；此前临时改用 `KillMode=process` 的用户升级后可恢复默认配置）。同时会在只读安装目录下于检查更新阶段提前提示，并更新官方 `systemd` 服务模板以默认将 `/opt/ecpa` 加入 `ReadWritePaths`。
- **修复 Linux 包装脚本客户端识别与桌面应用重启定位**：现可正确跟随包装脚本识别 VS Code 与 DeepSeek Harness CLI 安装路径，优化了 Linux 桌面应用停止与账号切换的进程匹配，并修复 macOS 账号切换重启 `.app` 应用时的启动定位。

## 新增

- **Linux 支持 Codex Desktop 检测与生命周期管理**：桌面端在 Linux 下现可检测 Codex Desktop（覆盖 `.desktop` 快捷方式、AppImage、Flatpak、Nix 及常见安装目录，并自动排除浏览器 WebApp 快捷方式），支持读取版本、从面板重启以及在账号切换后自动定位并重启客户端。

## 优化

- **内置 CPA 内核更新**：将内置打包的 CLIProxyAPI 内核从 `8.1.16` 更新至 `8.1.17`。
