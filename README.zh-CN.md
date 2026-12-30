<p align="center">
  <a href="README.md">English</a> |
  <strong>简体中文</strong> |
  <a href="README.ja.md">日本語</a>
</p>

<p align="center">
  <img src="src/assets/logo.jpg" width="112" alt="EasyCLIProxyAPI Logo">
</p>

<h1 align="center">EasyCLIProxyAPI</h1>

<p align="center">
  一站式 AI 账号聚合、本地多协议反代与 AI 编程工具管理控制台。<br>
  我们的目标是实现 token free（free 在这里的意思是自由）。
</p>

<p align="center">
  <a href="https://github.com/router-for-me/EasyCLIProxyAPI/releases/latest">
    <img src="https://img.shields.io/github/v/release/router-for-me/EasyCLIProxyAPI?style=flat-square" alt="Latest Release">
  </a>
  <img src="https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-blue?style=flat-square" alt="Platforms">
  <a href="LICENSE">
    <img src="https://img.shields.io/github/license/router-for-me/EasyCLIProxyAPI?style=flat-square" alt="License">
  </a>
  <a href="https://qm.qq.com/q/3queDaIG">
    <img src="https://img.shields.io/badge/QQ%E7%BE%A4-876054016-12B7F5?style=flat-square&logo=tencentqq&logoColor=white" alt="QQ 交流群">
  </a>
</p>

## 它能帮你做什么？

**EasyCLIProxyAPI (ECPA)** 是基于 [CLIProxyAPI](https://github.com/router-for-me/CLIProxyAPI) 打造的跨平台桌面端与 WebUI 管理工具。

如果你同时拥有多个 AI 订阅账号、中转/官方 API，以及多款 AI 编程工具，EasyCLIProxyAPI 可以帮你把它们全部整合到一个界面里轻松使用：

- **把多平台订阅和 API 变成一个统一本地接口** — 聚合多种账号与 API Key，自动完成 OpenAI / Claude / Gemini 协议互通，支持多号轮询与限流自动切换。
- **一键接入 16+ 主流 AI 编程工具** — 自动识别本机安装的 Claude Code、Codex、OpenCode、OpenClaw 等工具，可视化切换模型和配置，告别手改 JSON / TOML / YAML。
- **额度、用量与成本一目了然** — 实时查看各账号剩余额度、Token 消耗、缓存命中率、响应速度与预估费用。
- **桌面端 & 无头服务器全支持** — 支持 Windows / macOS / Linux 便携桌面版，也提供零桌面依赖的无头 **WebUI (`ecpa-web`)**，轻松部署到 Linux 服务器、VPS、NAS 或 Docker。

---

## 核心功能

### 统一本地反代与智能路由

![首页与本地 API 地址](docs/screenshots/zh-CN/1.png)

- **开箱即用的本地地址**：一键启停代理服务，直接复制 **OpenAI**、**Claude**、**Gemini** 三种兼容格式的本地 API 地址，接入任意支持自定义 API 的客户端。
- **跨协议自动转换**：让只支持 OpenAI 格式的工具也能用上 Claude，或把 OpenAI、Gemini、DeepSeek 等模型无缝接入 Claude 系工具。
- **多账号池化与自动容灾**：支持多账号/多 Key 分层路由、负载均衡和自动故障转移，单号限流自动切到可用账号。
- **实时路由拓扑图**：直观查看当前请求从客户端到模型、再到具体上游账号的实时走向。

### 多平台 OAuth 账号登录

![OAuth 账号授权](docs/screenshots/zh-CN/2.png)

- 直接在浏览器中登录现有 AI 订阅账号，每个平台均支持添加多个账号，轻松汇总额度。
- 内置支持 **Codex (ChatGPT)**、**Claude**、**Antigravity**、**Kimi**、**xAI (Grok)**、**Devin**、**GitHub Copilot**、**Muse (Meta)** **等**主流平台，并支持通过插件持续扩展更多平台。
- 支持手动粘贴回调链接，在远程服务器或无法自动跳转的环境下也能顺利完成授权。

### 多厂商 API 聚合接入

![API 接入与 Provider 聚合](docs/screenshots/zh-CN/3.png)

- 集中管理 **OpenAI 兼容渠道**、**Claude**、**Codex**、**Gemini**、**Gemini Interactions**、**Vertex AI**、**DeepSeek**、**z.ai Coding Plan**、**xAI**、**Meta** **等**上游 API。
- 支持一键拉取模型列表、渠道健康检测、自定义**模型别名与思考等级映射**，以及敏感词处理规则。

### AI 编程工具一键接入

![智能体客户端配置](docs/screenshots/zh-CN/5.png)

- 自动扫描本机已安装的命令行和桌面端 AI 编程工具（Windows 下同时支持 WSL 环境）。
- 一键同步可用模型目录、设置默认模型与子代理模型、管理 System Prompt，并支持浏览与管理 Codex 历史会话。
- 修改前自动备份原始配置，随时可一键还原，不用担心弄乱原有环境。

### 额度监控、用量统计与社区排行

![使用记录与 Token 统计](docs/screenshots/zh-CN/4.png)

- **额度总览**：集中查看各平台账号的剩余额度、额度窗口与重置时间，支持部分平台的额度重置操作。
- **用量与成本分析**：按时间、模型、渠道等维度统计请求量、输入/输出/思考/缓存 Token、成功率、TPS、平均延迟和预估费用，同时支持查看代理流量与本机 Agent 使用记录。
- **社区排行榜**：可选加入用量、缓存复用、稳定性和首字响应等社区榜单。

### 更多实用功能

- **MCP 与 Skills 管理**：统一增删改查、启停和导入导出 MCP 服务器（支持 `stdio` / `HTTP` / `SSE`），并集中浏览本地 Agent Skills。
- **新手模式**：内置分步引导向导，几分钟即可完成账号登录与第一个 AI 工具的接入。
- **插件生态**：内置插件商店，一键安装语义自动路由、第三方 OAuth / 渠道**等**各类扩展插件，按需持续扩展能力。
- **Antigravity 独立副本管理**：通过独立副本接入本地代理和模型，不改动原版安装，并支持按需与原版同步对话记录。
- **远程管理与无头 WebUI**：桌面端可直接连接管理运行在局域网或云服务器上的外部 CPA 实例；也可通过无头 **WebUI (`ecpa-web`)** 在 Linux / VPS / Docker 中独立运行。
- **多语言、主题定制与自动更新**：内置 6 种界面语言（简体中文、繁體中文、English、日本語、Русский、Português）、多套内置与自定义主题、系统托盘/菜单栏后台常驻、多镜像源加速下载以及应用内自动更新。

---

## 支持生态

### 支持的账号与 API 渠道

| 接入方式 | 支持平台 |
| --- | --- |
| **OAuth 账号登录** | Codex (ChatGPT)、Claude、Antigravity、Kimi、xAI (Grok)、Devin、GitHub Copilot、Muse (Meta) **等**（支持插件扩展更多平台） |
| **API Key 接入** | OpenAI 兼容（任意官方或中转站）、Claude、Codex、Gemini、Gemini Interactions、Vertex AI、DeepSeek、z.ai Coding Plan、xAI、Meta **等** |

### 支持的 AI 编程工具与客户端

| 类别 | 支持客户端 |
| --- | --- |
| **CLI / 终端工具** | Claude Code、Codex、OpenCode、OpenClaw、DeepSeek Harness、Hermes Agent、Pi、Oh My Pi、Grok Build、Copilot CLI、Antigravity CLI、Kimi Code **等** |
| **桌面端 / IDE 客户端** | Claude Desktop、VSCode Copilot、WorkBuddy / WorkBuddy AI、ZCode **等** |

---

## 快速开始

### 桌面端（推荐）

1. 前往 [GitHub Releases](https://github.com/router-for-me/EasyCLIProxyAPI/releases/latest) 下载对应系统的发行包。
2. 解压 ZIP / TAR.GZ（Windows / Linux）或打开 DMG（macOS），直接运行 **EasyCLIProxyAPI**。
3. 跟着 **新手模式**（或前往 **版本管理 → 首页**）启动代理、登录 OAuth 账号或添加 API，再一键配置你的 AI 编程工具即可开用。

### 无头 WebUI / 服务器部署（`ecpa-web`）

适合无桌面的 Linux 服务器、VPS、NAS 或 Docker 环境：

```bash
tar -xzf EasyCLIProxyAPI-web-v*-Linux-amd64.tar.gz
cd EasyCLIProxyAPI-web-v*-Linux-amd64
./EasyCLIProxyAPI-web
```

也可通过 Docker Compose（`deploy/`）一键部署。完整部署方式、systemd、Nginx/Caddy 反向代理及参数说明请查看 [无头 WebUI 部署指南](docs/headless-webui.md)。

使用 systemd 时可直接下载 [服务模板](deploy/ecpa-web.service)。若能看到新版却没有「立即升级」，请按 [WebUI 更新权限排查](docs/headless-webui.md#webui-update-permissions) 检查安装目录权限和 `ReadWritePaths`。

---

## 支持的平台与发行包

| 版本形态 | 操作系统 | 架构 | 格式 |
| --- | --- | --- | --- |
| **桌面端** | Windows | `amd64`、`aarch64` | ZIP |
| **桌面端** | macOS | `amd64`、`aarch64` | DMG |
| **桌面端** | Linux | `amd64`、`aarch64` | TAR.GZ |
| **无头 WebUI (`ecpa-web`)** | Linux / macOS | `amd64`、`aarch64` | TAR.GZ |
| **无头 WebUI (`ecpa-web`)** | Windows | `amd64`、`aarch64` | ZIP |
| **Docker** | Linux | `amd64`、`aarch64` | [`deploy/`](deploy/) |

软件内置 **版本管理** 页面，支持在 GitHub 官方源、GitCode 国内源及自定义镜像之间切换，并支持应用内自动更新。

---

## 进阶文档

- [无头 WebUI 与 Docker 部署指南（`ecpa-web`）](docs/headless-webui.md)
- [连接与管理外部 / 远程 CPA 实例](docs/remote-cpa.md)
- [自定义主题制作指南](docs/themes/custom-theme-guide.md)
- [自动更新说明](docs/automatic-updates.md)
- [语义自动路由插件说明](plugins/semantic-router/README.zh-CN.md)

## 社区与反馈

- **QQ 交流群**：`876054016`（[点击加群](https://qm.qq.com/q/3queDaIG)）
- **问题与建议**：[GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues)

## 相关项目与开源协议

- [CLIProxyAPI](https://github.com/router-for-me/CLIProxyAPI) — EasyCLIProxyAPI 所驱动的代理内核。
- 本项目基于 [MIT License](LICENSE) 开源。
