- ソフトウェアに関する不具合やご提案がありましたら、[GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) または [Discord](https://discord.gg/PxvX4D9kgs) までお寄せください。できるだけ早く対応いたします。

## 修正

- Windows のエージェント検出で `Microsoft\WindowsApps` のスタブ、VS Code の `copilot-shim`、無関係な Python の `Scripts\pi.exe`、または OpenCode デスクトップ GUI 本体バイナリを誤検出する問題を修正し、デスクトップ版ディレクトリでは同梱の `opencode-cli.exe` を優先解決するようにしました。

## 改善

- **汎用 CLI パス探索の強化**：mise、asdf、n、nvm、fnm（Windows のデフォルトエイリアスディレクトリを含む）、Scoop、Yarn、pnpm、Go、Python ユーザーディレクトリを自動スキャン対象に追加しました。macOS / Linux の GUI 起動時にログインシェルの `PATH` を補完し、Windows のレジストリ `PATH` 展開では入れ子の環境変数も再帰的に解決します。
- **各エージェント固有のインストール先・設定ディレクトリの拡充**：Claude Code、Windows 単体版 Codex インストーラー、OpenCode（`OPENCODE_INSTALL_DIR` / `XDG_BIN_DIR`）、Antigravity CLI（`~/.gemini/bin`）、VS Code Copilot（標準インストール先のフォールバック）、Kimi Code、Grok Build、Pi の一般的なパスを追加し、Oh My Pi のプロファイル設定ディレクトリにも対応しました。
- **Claude Desktop のクロスプラットフォーム検出強化**：Windows で Squirrel、Program Files、レジストリ、拡張 MSIX/AppX パッケージおよびデータディレクトリによる検出に対応し、Linux ではデータディレクトリ検出と Flatpak サンドボックス環境でのホスト `~/.config` フォールバックに対応しました。
