- 关于软件，如果您有任何问题或建议，请通过 [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) 或 [QQ群](https://qm.qq.com/q/3queDaIG) 反馈，我们会尽快处理。

## 修复

- 修复了手动更新时进度可能回退、待安装版本显示不准的问题。手动安装内核成功后，即使内核重启失败，下次启动也不会再安装之前排队的内核。

## 优化

- 手动更新优先于后台检查和下载。已保存的更新仍会保留，正在安装的更新不会被中断。
- 内置 CPA 内核更新至 8.1.43。

## 新增

- **z.ai Coding Plan 新接入默认使用 Codex Responses。** GLM-5.2、GLM-5.3（含 Flash 和 FlashX）及 GLM-5.4 在 Codex 中可选七档思考等级，默认 `max`。实际推理强度由模型映射。
- 旧版 Chat Completions 接入仍可使用，但思考等级可能不全。进入「API 接入」时会提示旧版用户，可在「z.ai Coding Plan」下重新添加 API Key，验证后删除旧条目。
- **Antigravity CLI（agy）支持多模型。** 在「智能体配置」中选择默认模型并应用配置，启动后可用 `/model` 切换当前 API Key 可用的模型。
- 配置后可复制 PowerShell 或 Bash / Zsh 启动命令，在项目目录的终端运行。复制的命令含完整 API Key，请勿分享。
