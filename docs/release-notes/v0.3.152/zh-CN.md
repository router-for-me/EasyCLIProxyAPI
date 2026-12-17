- 关于软件，如果您有任何问题或建议，请通过 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 反馈，我们会尽快处理。

## 新增

- **「Antigravity 管理」适配原版 `v2.41.1` 隔离副本构建**：新增 Windows x64 与 macOS Apple Silicon 平台的 `v2.41.1` 服务端补丁支持；Windows 端同时兼容 `v2.40.0` 及以上版本原版目录中的 `agy-desktop-helper.exe` 与 `agy-desktop-rtc.exe`，目录校验不再误报异常，构建隔离副本时也会自动复制这两个辅助程序。

## 修复

- **修复「Antigravity 管理」原版安装校验失败时提示不准确的问题**：当原版版本满足要求但文件校验未通过时，不再误报版本不兼容，改为直接显示文件校验失败及具体错误信息；无法构建时来源徽章同步显示警告状态，并在「原版来源」配置卡片中内联展示原因。
