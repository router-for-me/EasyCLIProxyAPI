- 关于软件，如果您有任何问题或建议，请通过 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 反馈，我们会尽快处理。

## 优化

- **独立 WebUI 现在会说明为什么无法升级。** 如果「版本管理」能检测到新版，却因安装目录或 `cpa-core` 子目录不可写而无法显示「立即升级」，应用卡片会标出具体路径，并区分目录只读和运行用户缺少写入权限。应用自动更新受限时，仍可单独设置内核更新。
- Linux 用户可从提示直接打开[权限排查指南](https://github.com/router-for-me/EasyCLIProxyAPI/blob/main/docs/headless-webui.md#webui-update-permissions)，核对目录权限和 systemd 的 `ReadWritePaths`。修改服务配置后，请重启服务并再次点击「检查更新」。
