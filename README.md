<p align="center">
  <strong>English</strong> |
  <a href="README.zh-CN.md">简体中文</a> |
  <a href="README.ja.md">日本語</a>
</p>

<p align="center">
  <img src="src/assets/logo.jpg" width="112" alt="EasyCLIProxyAPI Logo">
</p>

<h1 align="center">EasyCLIProxyAPI</h1>

<p align="center">
  All-in-one AI account aggregation, local API proxy, and AI coding agent manager.<br>
  Our goal is to make tokens free—as in freedom.
</p>

<p align="center">
  <a href="https://github.com/router-for-me/EasyCLIProxyAPI/releases/latest">
    <img src="https://img.shields.io/github/v/release/router-for-me/EasyCLIProxyAPI?style=flat-square" alt="Latest Release">
  </a>
  <img src="https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-blue?style=flat-square" alt="Platforms">
  <a href="LICENSE">
    <img src="https://img.shields.io/github/license/router-for-me/EasyCLIProxyAPI?style=flat-square" alt="License">
  </a>
  <a href="https://discord.gg/PxvX4D9kgs">
    <img src="https://img.shields.io/badge/Discord-Join%20Server-5865F2?style=flat-square&logo=discord&logoColor=white" alt="Discord">
  </a>
</p>

## What is EasyCLIProxyAPI?

**EasyCLIProxyAPI (ECPA)** is a cross-platform desktop app and WebUI console powered by [CLIProxyAPI](https://github.com/router-for-me/CLIProxyAPI).

If you juggle multiple AI subscriptions, third-party API providers, and AI coding tools, EasyCLIProxyAPI puts everything in one clean interface:

- **Turn subscriptions & APIs into one unified local endpoint** — Pool multiple accounts and providers together with automatic OpenAI / Claude / Gemini protocol conversion and smart failover.
- **One-click setup for 16+ AI coding tools** — Auto-detects tools like Claude Code, Codex, OpenCode, OpenClaw, and more. Switch models and providers visually without hand-editing JSON/TOML/YAML files.
- **Full visibility over quotas, usage & costs** — Monitor remaining subscription quotas, token consumption, cache hit rates, latency, and estimated spending in real time.
- **Desktop or Headless Server** — Run natively on Windows, macOS, and Linux, or deploy the lightweight headless **WebUI (`ecpa-web`)** on a VPS, NAS, or Docker container.

---

## Key Features

### Unified Local Proxy & Smart Routing

![Home dashboard and local API endpoints](docs/screenshots/en/1.png)

- **Ready-to-use local endpoints**: Start the proxy in one click and copy unified **OpenAI**, **Claude**, or **Gemini** compatible API addresses for any app or SDK.
- **Seamless protocol conversion**: Use Claude models in OpenAI-compatible clients, or route OpenAI, Gemini, and DeepSeek models to Claude tools automatically.
- **Multi-account pooling & failover**: Combine multiple accounts and API keys with priority tiers, load balancing, and automatic failover when an account hits a rate limit.
- **Live Routing Map**: Watch active requests flow from clients to models and upstream accounts in real time.

### Multi-Platform OAuth Account Sign-In

![OAuth account authorization](docs/screenshots/en/2.png)

- Sign in directly via your browser using existing accounts — add multiple accounts per platform to pool quotas effortlessly.
- Built-in support for **Codex (ChatGPT)**, **Claude**, **Antigravity**, **Kimi**, **xAI (Grok)**, **Devin**, **GitHub Copilot**, **Muse (Meta)**, **and more** — continuously extensible via plugins.
- Supports manual callback paste for headless servers or environments where browser redirect is unavailable.

### Multi-Provider API Aggregation

![API provider aggregation](docs/screenshots/en/3.png)

- Bring all your API keys together across **OpenAI-compatible providers**, **Claude**, **Codex**, **Gemini**, **Gemini Interactions**, **Vertex AI**, **DeepSeek**, **z.ai Coding Plan**, **xAI**, **Meta**, **and more**.
- Fetch available model catalogs automatically, run health checks, create custom **model & thinking aliases**, and configure sensitive-word rules.

### One-Click AI Coding Tool Setup

![Agent client configuration](docs/screenshots/en/5.png)

- Automatically detects installed AI CLI tools and desktop apps on your machine (including Windows WSL environments).
- Apply configurations in one click: sync available models, set default and subagent models, manage system prompts, and browse or edit Codex sessions.
- Every change automatically backs up your original config so you can restore it safely at any time.

### Quota Monitoring, Usage Analytics & Community Ranking

![Usage history and token analytics](docs/screenshots/en/4.png)

- **Quota Dashboard**: Check remaining quotas, usage windows, and reset times across your connected accounts at a glance.
- **Usage & Cost Analytics**: Inspect total requests, token breakdown (input, output, reasoning, cache), success rate, throughput (TPS), latency, and estimated costs — covering both proxy traffic and local AI agent activity.
- **Community Ranking**: Optionally join leaderboards to compare usage volume, cache reuse, reliability, and response speed.

### More Built-In Capabilities

- **MCP & Skills Manager**: Centrally configure, toggle, and import/export MCP servers (`stdio` / `HTTP` / `SSE`) and browse local Agent Skills in one place.
- **Beginner Mode**: A guided step-by-step setup wizard that helps new users sign in and connect their first AI tool in minutes.
- **Plugin Ecosystem**: Built-in Plugin Store for one-click installation of semantic auto-routing, third-party OAuth/provider integrations, **and more** — continuously extensible on demand.
- **Antigravity Manager**: Run an isolated Antigravity copy connected to your local proxy without touching your original installation, with optional conversation history sync.
- **Remote & Headless WebUI**: Connect the desktop app to manage a remote CLIProxyAPI server on your LAN or cloud, or deploy the standalone headless **WebUI (`ecpa-web`)** via binary, systemd, or Docker.
- **Themes, Languages & Auto-Updates**: 6 interface languages (English, 简体中文, 繁體中文, 日本語, Русский, Português), built-in & custom themes, system tray / menu bar background mode, fast download mirrors, and in-app auto-updates.

---

## Supported Ecosystem

### Providers

| Access Method | Supported Platforms |
| --- | --- |
| **OAuth Sign-In** | Codex (ChatGPT), Claude, Antigravity, Kimi, xAI (Grok), Devin, GitHub Copilot, Muse (Meta), **and more** (extensible via plugins) |
| **API Keys** | OpenAI-compatible (any custom/relay endpoint), Claude, Codex, Gemini, Gemini Interactions, Vertex AI, DeepSeek, z.ai Coding Plan, xAI, Meta, **and more** |

### AI Coding Tools & Clients

| Category | Supported Clients |
| --- | --- |
| **CLI & Terminal Agents** | Claude Code, Codex, OpenCode, OpenClaw, DeepSeek Harness, Hermes Agent, Pi, Oh My Pi, Grok Build, Copilot CLI, Antigravity CLI, Kimi Code, **and more** |
| **Desktop & IDE Clients** | Claude Desktop, VSCode Copilot, WorkBuddy / WorkBuddy AI, ZCode, **and more** |

---

## Quick Start

### Desktop App

1. Download the release package for your OS from [GitHub Releases](https://github.com/router-for-me/EasyCLIProxyAPI/releases/latest).
2. Extract the ZIP / TAR.GZ archive (Windows / Linux) or open the DMG (macOS) and launch **EasyCLIProxyAPI**.
3. Use **Beginner Mode** (or follow **Version Management → Home**) to start the proxy, sign in to an OAuth account or add an API provider, and connect your AI coding tool in one click.

### Headless WebUI / Server (`ecpa-web`)

Ideal for Linux servers, VPS, NAS, or Docker environments with no desktop GUI:

```bash
tar -xzf EasyCLIProxyAPI-web-v*-Linux-amd64.tar.gz
cd EasyCLIProxyAPI-web-v*-Linux-amd64
./EasyCLIProxyAPI-web
```

Or deploy via Docker Compose (`deploy/`). See the [Headless WebUI Deployment Guide](docs/headless-webui.md) for systemd, Docker, Nginx/Caddy, and startup options.

For systemd, start with the [service template](deploy/ecpa-web.service). If a newer version appears without **Update Now**, check directory permissions and `ReadWritePaths` in the [WebUI update troubleshooting guide (Chinese)](docs/headless-webui.md#webui-update-permissions).

---

## Supported Platforms

| Edition | Operating System | Architecture | Package |
| --- | --- | --- | --- |
| **Desktop App** | Windows | `amd64`, `aarch64` | ZIP |
| **Desktop App** | macOS | `amd64`, `aarch64` | DMG |
| **Desktop App** | Linux | `amd64`, `aarch64` | TAR.GZ |
| **Headless WebUI (`ecpa-web`)** | Linux / macOS | `amd64`, `aarch64` | TAR.GZ |
| **Headless WebUI (`ecpa-web`)** | Windows | `amd64`, `aarch64` | ZIP |
| **Docker** | Linux | `amd64`, `aarch64` | [`deploy/`](deploy/) |

In-app updates and download mirror switching (GitHub, GitCode, and custom mirrors) are available in **Version Management**.

---

## Documentation

- [Headless WebUI & Docker Deployment (`ecpa-web`)](docs/headless-webui.md)
- [Connect & Manage Remote CPA Instances](docs/remote-cpa.md)
- [Custom Themes Guide](docs/themes/custom-theme-guide.md)
- [Automatic Updates](docs/automatic-updates.md)
- [Semantic Auto-Router Plugin (zh-CN)](plugins/semantic-router/README.zh-CN.md)

## Community & Support

- **Discord**: [Join our Discord server](https://discord.gg/PxvX4D9kgs)
- **Bug Reports & Feature Requests**: [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues)

## Related Project & License

- [CLIProxyAPI](https://github.com/router-for-me/CLIProxyAPI) — the proxy core powering EasyCLIProxyAPI.
- Released under the [MIT License](LICENSE).
