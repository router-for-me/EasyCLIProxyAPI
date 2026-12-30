# EasyCLIProxyAPI 无头 Linux WebUI 部署指南 (`ecpa-web`)

`ecpa-web` 是 EasyCLIProxyAPI 的独立无头 WebUI 服务端二进制，复用完整的 Rust 核心业务（`ecpa-core`）与前端管理界面，**零 GTK / WebKit / DBus 桌面依赖**，可直接部署在无桌面环境的 Linux 服务器、VPS、Docker 容器或 ARM 设备上。

---

## 1. 快速启动

从 Release 下载对应平台的 WebUI 便携包（支持 `Linux` / `Darwin` 的 `.tar.gz` 与 `Windows` 的 `.zip`，涵盖 `amd64` 与 `aarch64`）并解压：

```bash
# Linux / macOS
tar -xzf EasyCLIProxyAPI-web-v*-Linux-amd64.tar.gz
cd EasyCLIProxyAPI-web-v*-Linux-amd64
./EasyCLIProxyAPI-web
```

```powershell
# Windows (PowerShell)
.\EasyCLIProxyAPI-web.exe
```

默认监听 `http://127.0.0.1:9317`。首次启动且未指定 `--password` / `ECPA_WEB_PASSWORD` 时，系统会自动生成强随机的 **ECPA WebUI 登录密码**（`ecpa-...`）并在终端打印一次，以 PBKDF2-HMAC-SHA256 哈希保存至数据目录 `config.toml` 的 `[webui]` 段（Unix 权限 `0600`）。

`ecpa-web` 采用**独立 WebUI 登录密码鉴权**，与 CPA 内核管理密钥（`management.secret-key`）完全分离：修改、清空或哈希 CPA 管理密钥不会影响 WebUI 登录。会话 Cookie（`HttpOnly; SameSite=Strict`，默认 12 小时，勾选“保持登录”为 30 天）由 `[webui].session_secret` 与版本号签名——修改或重置 WebUI 密码后，其他设备的既有会话会立刻失效。

> 建议通过 SSH 端口转发（`ssh -L 9317:127.0.0.1:9317 user@server`）或前置 HTTPS 反向代理访问。登录后可在 ECPA WebUI 的「快捷配置 → 服务与访问 → 服务与连接」中修改监听 IP / 端口（保存到 `config.toml` 的 `[webui]` 段，重启 `ecpa-web` 后生效）以及修改 WebUI 登录密码。

---

## 2. 启动参数与环境变量

配置优先级：`命令行参数 > 环境变量 > <data-dir>/config.toml [webui] > 默认值`。

| 命令行参数 | 环境变量 | 默认值 | 说明 |
| :--- | :--- | :--- | :--- |
| `--host <ADDR>` | `ECPA_WEB_HOST` | `127.0.0.1` | 监听地址（如需公网/局域网访问可设为 `0.0.0.0`） |
| `--port <PORT>` | `ECPA_WEB_PORT` | `9317` | WebUI 监听端口 |
| `--data-dir <PATH>` | `ECPA_DATA_DIR` | 二进制同级目录 | 配置（`config.toml`）、CPA 内核、凭据与 SQLite 统计存储目录 |
| `--password <PASS>` | `ECPA_WEB_PASSWORD` | 自动生成 | 启动时随时设置或重置独立的 ECPA WebUI 登录密码（哈希保存至 `config.toml [webui]`，变更后旧会话立即失效） |
| `--trusted-proxy-cidrs <CIDRS>` | `ECPA_WEB_TRUSTED_PROXY_CIDRS` | 空 | 逗号分隔的可信反代 IP/CIDR（如 `127.0.0.1/32,::1/128,172.16.0.0/12`），仅对匹配来源信任 `X-Forwarded-*` |
| `--trust-proxy` | `ECPA_WEB_TRUST_PROXY=1` | `false` | 信任回环与内网私网段（RFC1918 / ULA）反代传入的 `X-Forwarded-Proto` / `X-Forwarded-Host` / `X-Forwarded-For` |
| `--tls-cert <PATH>` | `ECPA_WEB_TLS_CERT` | 空 | 内置 HTTPS PEM 证书链（需与 `--tls-key` 同时提供） |
| `--tls-key <PATH>` | `ECPA_WEB_TLS_KEY` | 空 | 内置 HTTPS PEM 私钥 |
| `--static-dir <PATH>` | `ECPA_WEB_STATIC_DIR` | 内嵌 `dist/` | 覆盖内嵌前端资源目录（用于调试或自定义前端构建） |

---

## 3. systemd 服务部署

### 首次安装

下载并解压对应架构的 **WebUI 便携包**，保留整个目录。打开 [ecpa-web.service 模板](../deploy/ecpa-web.service)，点击 **Download raw file**，将文件保存为 `ecpa-web.service`，放在解压目录的**旁边**。如果从源码仓库操作，可以先执行 `cp deploy/ecpa-web.service ./ecpa-web.service`。

在包含这两项的目录执行以下命令。示例假设只有一个解压目录，请按实际版本和架构修改路径。已有服务请直接看[更新权限排查](#webui-update-permissions)。

```bash
sudo useradd --system --user-group --home-dir /var/lib/ecpa --shell /usr/sbin/nologin ecpa
sudo install -d -o ecpa -g ecpa -m 0755 /opt/ecpa
sudo install -d -o ecpa -g ecpa -m 0700 /var/lib/ecpa
sudo cp -R EasyCLIProxyAPI-web-v*-Linux-amd64/. /opt/ecpa/
sudo chown ecpa:ecpa /opt/ecpa /opt/ecpa/cpa-core
sudo install -m 0644 ecpa-web.service /etc/systemd/system/ecpa-web.service
sudo systemctl daemon-reload
sudo systemctl enable --now ecpa-web
sudo systemctl status ecpa-web --no-pager
sudo journalctl -u ecpa-web -b -n 50 --no-pager
```

模板默认监听 `127.0.0.1:9317`。首次启动的密码见日志，请勿公开分享。也可以在启动前创建仅 root 可读的 `/etc/ecpa-web.env`，写入 `ECPA_WEB_PASSWORD`。使用 [SSH 隧道](#1-快速启动)或反向代理访问。登录后打开「版本管理」，点击应用卡片的「检查更新」。

<a id="webui-update-permissions"></a>

### 能看到新版本，却没有「立即升级」

面板内升级会替换应用文件，也可能写入随包提供的内核压缩包。运行服务的用户必须能在**安装目录及其 `cpa-core` 子目录**创建、重命名和删除文件。仅允许写入数据目录 `/var/lib/ecpa` 无法完成应用更新。若管理员有意锁定安装目录，可保留只读配置，手动更新便携包。Docker 部署请更新镜像并重新创建容器。

先检查实际生效的服务配置和目录。下面以模板的 `ecpa-web.service`、用户和组 `ecpa`、安装目录 `/opt/ecpa` 为例。自定义部署请替换为实际值。

```bash
systemctl show ecpa-web -p User -p Group -p ProtectSystem -p ReadWritePaths -p DropInPaths
ls -ld /opt/ecpa /opt/ecpa/cpa-core
ls -l /opt/ecpa/EasyCLIProxyAPI-web /opt/ecpa/portable-app.json /opt/ecpa/core-version.txt
```

| 提示或现象 | 排查方向 |
| --- | --- |
| 目录为只读（`Read-only file system`） | 检查挂载是否只读。使用 `ProtectSystem=strict` 时，核对 `ReadWritePaths` 是否包含安装目录。 |
| 运行用户没有写入权限（`Permission denied`） | 检查两个目录的属主和权限。即使服务允许写入，`root:root` 的 `0755` 目录仍不允许 `ecpa` 写入。 |
| 提示便携目录不完整，或安装不支持自更新 | 确认使用完整的 WebUI 便携包，保留原始文件名、版本标记、`core-version.txt` 和 `cpa-core/`。 |

两种权限问题可能同时存在。按检查结果执行对应步骤。

1. **允许服务写入安装目录。** 若 `ReadWritePaths` 缺少安装目录，运行 `sudo systemctl edit ecpa-web`，在编辑区加入以下内容。保留已有的可写路径和安全配置。若底层文件系统本身只读，需要先调整挂载或迁移到可写目录。

   ```ini
   [Service]
   ReadWritePaths=/opt/ecpa
   ```

2. **允许服务用户写入两个目录。** 以下命令适用于模板用户和独立安装目录。无需把服务改为 root，也无需给所有用户开放写权限。

   ```bash
   sudo chown ecpa:ecpa /opt/ecpa /opt/ecpa/cpa-core
   sudo chmod u+rwx /opt/ecpa /opt/ecpa/cpa-core
   ```

3. **重启并验证。** 重启会短暂中断 WebUI 和托管内核。服务恢复后刷新「版本管理」并再次「检查更新」。有可用新版时应出现「立即升级」。已是最新版时，确认权限告警消失即可。

   ```bash
   sudo systemctl daemon-reload
   sudo systemctl restart ecpa-web
   systemctl is-active ecpa-web
   systemctl show ecpa-web -p ReadWritePaths
   ```

如需进一步确认，可在服务的挂载命名空间内以运行用户检查两个目录。直接在主机上以 root 测试会漏掉服务的只读限制。

```bash
pid=$(systemctl show ecpa-web -p MainPID --value)
sudo nsenter -t "$pid" -m -- runuser -u ecpa -- sh -c '
  for dir in /opt/ecpa /opt/ecpa/cpa-core; do
    if test -w "$dir"; then echo "$dir 可写"; else echo "$dir 不可写"; fi
  done'
```

Linux / macOS 便携版自 v0.3.134 起通过同 PID 的 `execve` 重启应用。无需修改 systemd 的 `KillMode`。

## 4. Docker / Docker Compose 部署

```bash
cd deploy
docker compose up -d --build
docker compose logs -f ecpa-web
```

- 数据持久化目录：`/data`（映射 `./data:/data`）
- 首次启动如未设置 `ECPA_WEB_PASSWORD`，请从 `docker compose logs ecpa-web` 查看自动生成的初始 WebUI 登录密码。

---

## 5. 反向代理配置（Nginx / Caddy）

### Nginx（注意为 SSE 事件流关闭缓冲）

```nginx
server {
    listen 443 ssl http2;
    server_name ecpa.example.com;

    ssl_certificate     /etc/letsencrypt/live/ecpa.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/ecpa.example.com/privkey.pem;

    client_max_body_size 64m;

    location /api/events {
        proxy_pass http://127.0.0.1:9317;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_buffering off;
        proxy_cache off;
        proxy_read_timeout 3600s;
    }

    location / {
        proxy_pass http://127.0.0.1:9317;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
    }
}
```

启动 `ecpa-web` 时请附带 `--trusted-proxy-cidrs 127.0.0.1/32,::1/128`（或 `--trust-proxy` / `ECPA_WEB_TRUSTED_PROXY_CIDRS`），使登录 Cookie 自动附带 `Secure` 标记并按最右侧非代理来源准确限流。

### Caddy

```caddyfile
ecpa.example.com {
    reverse_proxy 127.0.0.1:9317 {
        flush_interval -1
    }
}
```

---

## 6. 远程无头 OAuth 授权说明

在无头 WebUI 模式下：
1. 点击 OAuth 登录按钮后，浏览器会自动在新标签页打开对应平台的授权链接。
2. 完成登录后，若回调地址指向无法直接访问的 `http://localhost:...`，只需从浏览器地址栏复制完整的回调 URL，粘贴到 OAuth 卡片下方的「手动提交回调」输入框提交即可完成授权。

---

## 7. 本地源码编译

```bash
# 1. 构建共享前端
bun install --frozen-lockfile
bun run build

# 2. 仅编译无头 WebUI 后端（不拉取 Tauri/GTK/WebKit）
cargo build --manifest-path src-tauri/Cargo.toml -p ecpa-web --release
```

开发联调时可以同时运行 `ecpa-web --password dev-password`（默认 `127.0.0.1:9317`，启动时随时可通过 `--password` 或 `ECPA_WEB_PASSWORD` 指定/重置密码）和 `bun run dev`（`vite.config.js` 已自动将 `/api`、`/v0`、`/v1`、`/v1beta`、`/v8`、`/openai/v1`、`/backend-api/codex`、`/healthz` 代理到 `http://127.0.0.1:9317`）。
