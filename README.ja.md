<p align="center">
  <a href="README.md">English</a> |
  <a href="README.zh-CN.md">简体中文</a> |
  <strong>日本語</strong>
</p>

<p align="center">
  <img src="src/assets/logo.jpg" width="112" alt="EasyCLIProxyAPI Logo">
</p>

<h1 align="center">EasyCLIProxyAPI</h1>

<p align="center">
  AI アカウント統合・ローカル API プロキシ・AI コーディングツール管理のオールインワンコンソール。<br>
  私たちの目標は、トークンを free（無料ではなく、自由という意味）にすることです。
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

## EasyCLIProxyAPI でできること

**EasyCLIProxyAPI (ECPA)** は、[CLIProxyAPI](https://github.com/router-for-me/CLIProxyAPI) をベースにしたクロスプラットフォーム対応のデスクトップアプリ＆ WebUI コンソールです。

複数の AI サブスクリプション、各種 API プロバイダー、そして AI コーディングツールをひとつの画面でまとめて管理できます。

- **複数のアカウントや API を統一ローカルエンドポイントに集約** — OpenAI / Claude / Gemini 互換の統一エンドポイントを提供し、プロトコル変換や複数アカウントのフェイルオーバーを自動で行います。
- **16 以上の AI コーディングツールをワンクリック設定** — Claude Code、Codex、OpenCode、OpenClaw などを自動検出し、JSON / TOML / YAML を手編集することなくモデルや接続先を設定できます。
- **クォータ・使用量・コストを見える化** — 残クォータ、トークン消費量、キャッシュヒット率、応答速度、推定コストをリアルタイムに確認できます。
- **デスクトップ＆ヘッドレスサーバー両対応** — Windows / macOS / Linux デスクトップ版に加え、Linux サーバー・VPS・NAS・Docker 向けの軽量なヘッドレス **WebUI (`ecpa-web`)** も提供します。

---

## 主な機能

### 統一ローカルプロキシ＆スマートルーティング

![ホーム画面とローカル API エンドポイント](docs/screenshots/jp/1.png)

- **すぐに使えるローカルエンドポイント**：ワンクリックでプロキシを起動し、**OpenAI**・**Claude**・**Gemini** 互換の API アドレスをコピーしてあらゆるクライアントから利用できます。
- **プロトコル自動変換**：OpenAI 互換クライアントから Claude モデルを使ったり、Claude 系ツールで OpenAI・Gemini・DeepSeek モデルを利用したりできます。
- **複数アカウントのプーリング＆フェイルオーバー**：優先度ティアや負荷分散を設定し、レート制限時は利用可能な別アカウントへ自動で切り替えます。
- **リアルタイムルーティングマップ**：クライアントからモデル、上流アカウントへのリクエストの流れをリアルタイムに可視化します。

### マルチプラットフォーム OAuth ログイン

![OAuth アカウント認証](docs/screenshots/jp/2.png)

- 既存のサブスクリプションアカウントでブラウザーから直接サインインでき、プラットフォームごとに複数アカウントの追加に対応します。
- **Codex (ChatGPT)**、**Claude**、**Antigravity**、**Kimi**、**xAI (Grok)**、**Devin**、**GitHub Copilot**、**Muse (Meta)** **など**の主要プラットフォームに標準対応し、プラグインでさらなる拡張も可能です。
- 自動リダイレクトが使えないリモートサーバー環境向けに、コールバック URL の手動貼り付けにも対応します。

### マルチプロバイダー API 統合

![API 接続とプロバイダー統合](docs/screenshots/jp/3.png)

- **OpenAI 互換プロバイダー**、**Claude**、**Codex**、**Gemini**、**Gemini Interactions**、**Vertex AI**、**DeepSeek**、**z.ai Coding Plan**、**xAI**、**Meta** **など**の API キーを一元管理できます。
- モデル一覧の自動取得、ヘルスチェック、カスタム**モデル／推論エイリアス**、禁止語・置換ルールの管理に対応します。

### AI コーディングツールのワンクリック設定

![エージェントクライアント設定](docs/screenshots/jp/5.png)

- インストール済みの CLI / デスクトップ AI ツールを自動検出します（Windows では WSL 環境にも対応）。
- 利用可能なモデルカタログの同期、既定モデル・サブエージェントモデルの設定、システムプロンプト管理、Codex セッション履歴の閲覧・編集を画面から完結できます。
- 設定適用前に元の設定ファイルを自動バックアップするため、いつでも安全に復元できます。

### クォータ監視・使用量分析・コミュニティランキング

![使用履歴と Token 統計](docs/screenshots/jp/4.png)

- **クォータ一覧**：各アカウントの残りクォータやリセット時期をひと目で確認できます（一部プロバイダーではクォータリセット操作にも対応）。
- **使用量・コスト分析**：期間・モデル・プロバイダー別にリクエスト数、トークン内訳（入力・出力・推論・キャッシュ）、成功率、TPS、平均遅延、推定コストを可視化。プロキシ経由とローカル Agent の両方の履歴を確認できます。
- **コミュニティランキング**：任意参加で使用量、キャッシュ再利用、安定性、初回応答速度のランキングに参加できます。

### その他の便利な機能

- **MCP ＆スキル管理**：MCP サーバー（`stdio` / `HTTP` / `SSE`）の追加・編集・JSON インポート／エクスポートと、ローカル Agent スキルの閲覧を一元化します。
- **初心者モード**：ステップバイステップのセットアップガイドで、初めてでも数分でアカウント接続から AI ツール設定まで完了できます。
- **プラグインエコシステム**：内蔵プラグインストアからセマンティック自動ルーティング、サードパーティ OAuth / プロバイダー**など**の拡張プラグインをワンクリック導入でき、機能を自在に拡張できます。
- **Antigravity マネージャー**：元の環境を変更せずにローカルプロキシへ接続できる独立コピーを管理でき、会話履歴の同期にも対応します。
- **リモート管理＆ヘッドレス WebUI**：LAN やクラウド上の外部 CPA サーバーをデスクトップから管理できるほか、デスクトップ環境不要のスタンドアロン **WebUI (`ecpa-web`)** をバイナリ・systemd・Docker で運用できます。
- **多言語・カスタムテーマ・自動アップデート**：6 言語（日本語、English、简体中文、繁體中文、Русский、Português）、内蔵＆カスタムテーマ、メニューバー／システムトレイ常駐、ミラー切替、アプリ内自動更新に対応します。

---

## 対応エコシステム

### 対応プロバイダー

| 接続方式 | 対応プラットフォーム |
| --- | --- |
| **OAuth ログイン** | Codex (ChatGPT)、Claude、Antigravity、Kimi、xAI (Grok)、Devin、GitHub Copilot、Muse (Meta) **など**（プラグインでさらなる拡張に対応） |
| **API キー接続** | OpenAI 互換（任意の公式・中継エンドポイント）、Claude、Codex、Gemini、Gemini Interactions、Vertex AI、DeepSeek、z.ai Coding Plan、xAI、Meta **など** |

### 対応 AI コーディングツール＆クライアント

| カテゴリ | 対応クライアント |
| --- | --- |
| **CLI / ターミナルツール** | Claude Code、Codex、OpenCode、OpenClaw、DeepSeek Harness、Hermes Agent、Pi、Oh My Pi、Grok Build、Copilot CLI、Antigravity CLI、Kimi Code **など** |
| **デスクトップ / IDE クライアント** | Claude Desktop、VSCode Copilot、WorkBuddy / WorkBuddy AI、ZCode **など** |

---

## クイックスタート

### デスクトップ版（おすすめ）

1. [GitHub Releases](https://github.com/router-for-me/EasyCLIProxyAPI/releases/latest) から、お使いの OS に対応するパッケージをダウンロードします。
2. Windows / Linux はアーカイブを展開、macOS は DMG を開いて **EasyCLIProxyAPI** を起動します。
3. **初心者モード**（または **バージョン管理 → ホーム**）に沿ってプロキシを起動し、OAuth ログインまたは API 接続を行ったあと、使いたい AI ツールをワンクリックで設定します。

### ヘッドレス WebUI / サーバー運用（`ecpa-web`）

GUI のない Linux サーバー・VPS・NAS・Docker 環境向け：

```bash
tar -xzf EasyCLIProxyAPI-web-v*-Linux-amd64.tar.gz
cd EasyCLIProxyAPI-web-v*-Linux-amd64
./EasyCLIProxyAPI-web
```

Docker Compose（`deploy/`）でのデプロイにも対応しています。systemd、Docker、Nginx / Caddy の設定手順は [ヘッドレス WebUI デプロイガイド（zh-CN）](docs/headless-webui.md) をご覧ください。

systemd では [サービスのテンプレート](deploy/ecpa-web.service) を使用できます。新しいバージョンがあるのに「今すぐ更新」が表示されない場合は、[WebUI 更新のトラブルシューティング（中国語）](docs/headless-webui.md#webui-update-permissions) でディレクトリの権限と `ReadWritePaths` を確認してください。

---

## 対応プラットフォーム

| エディション | OS | アーキテクチャ | 形式 |
| --- | --- | --- | --- |
| **デスクトップ版** | Windows | `amd64`、`aarch64` | ZIP |
| **デスクトップ版** | macOS | `amd64`、`aarch64` | DMG |
| **デスクトップ版** | Linux | `amd64`、`aarch64` | TAR.GZ |
| **ヘッドレス WebUI (`ecpa-web`)** | Linux / macOS | `amd64`、`aarch64` | TAR.GZ |
| **ヘッドレス WebUI (`ecpa-web`)** | Windows | `amd64`、`aarch64` | ZIP |
| **Docker** | Linux | `amd64`、`aarch64` | [`deploy/`](deploy/) |

**バージョン管理** 画面からダウンロードミラー（GitHub・GitCode・カスタムミラー）の切替とアプリ内自動アップデートを利用できます。

---

## ドキュメント

- [ヘッドレス WebUI ＆ Docker デプロイガイド（`ecpa-web` / zh-CN）](docs/headless-webui.md)
- [外部・リモート CPA インスタンスの接続と管理（EN）](docs/remote-cpa.md)
- [カスタムテーマガイド](docs/themes/custom-theme-guide.md)
- [自動アップデートについて](docs/automatic-updates.md)
- [セマンティック自動ルーティングプラグイン（zh-CN）](plugins/semantic-router/README.zh-CN.md)

## コミュニティ・お問い合わせ

- **Discord**: [Discord サーバーに参加](https://discord.gg/PxvX4D9kgs)
- **不具合報告・ご提案**: [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues)

## 関連プロジェクト・ライセンス

- [CLIProxyAPI](https://github.com/router-for-me/CLIProxyAPI) — EasyCLIProxyAPI の中核となるプロキシコア。
- [MIT License](LICENSE) の下で公開されています。
