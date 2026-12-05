- ソフトウェアに関する不具合やご提案がありましたら、[GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) または [Discord](https://discord.gg/PxvX4D9kgs) までお寄せください。できるだけ早く対応いたします。

## 修正

- **Linux のログインシェル検出のハングと空キャッシュの固定化**：Linux で対話型ログインシェルの検出が端末のジョブ制御シグナルで停止し、空の結果を永続キャッシュしてしまう問題を修正しました。独立セッション実行・10 秒タイムアウト・フォールバックに対応し、手動更新時には失敗キャッシュを再試行します。
- **Linux AppImage 環境変数によるホスト側クライアントへの干渉**：Linux AppImage 実行時に外部クライアントの検出や起動を行う際、マウントディレクトリ由来の `LD_LIBRARY_PATH`、`PATH`、`PYTHONHOME`、`XDG_DATA_DIRS` や強制 GTK 設定を除去し、同梱ライブラリとの競合を防ぎます。
- **Linux デスクトップ版のバージョン検出による GUI 誤起動と検出漏れ**：Linux の Claude Desktop、OpenCode Desktop、DeepSeek Harness Desktop、StepCode、WorkBuddy、ZCode で Electron GUI バイナリを実行せずメタデータ（`package.json`、`app.asar`、パス、パッケージ情報）からバージョンを取得するようにしました。あわせて `.desktop`（Flatpak / Snap を含む）と AppImage の検索を追加し、OpenCode CLI による GUI 誤選択、シンボリックリンク経由の Copilot shim 誤検出、Snap 版 VS Code 未検出を修正しました。

## 改善

- **Unix ツールチェーンの PATH 優先順位と Linux アカウント切替の整合**：GUI 起動時のシステム既定 `PATH` がログインシェルやバージョン管理ツールのディレクトリを隠さないようにし、自然順ソートと NVM デフォルトエイリアス解決に対応しました。Linuxbrew、Nix、Flatpak、Snap、Yarn、Deno、XDG パスを追加し、アカウント切替でも Linux 版 Antigravity Desktop・Claude Desktop・Windsurf / Devin および `XDG_CONFIG_HOME` の検出・再起動に対応しました。
- **複数 Agent の環境変数連携と壊れた shim からのフォールバック**：ログインシェルから各クライアントの設定ディレクトリ環境変数（Claude Code の `CLAUDE_CONFIG_DIR` や OpenCode の `OPENCODE_CONFIG_DIR` を含む）を取得し `~/` を展開できるようにしました。また、CLI の先頭候補が壊れた shim の場合は動作する次のインストール先へ自動フォールバックします。
- **各クライアント固有パスの互換性向上**：Claude Code のローカル配置（`~/.claude/local`）、Hermes の仮想環境・pipx、OMP の `.yaml` 設定と `BUN_INSTALL`、DeepSeek Harness の複数プロファイル時のフォールバック、旧 Kimi Code（`~/.kimi`）、旧 WorkBuddy の `models.json`、VS Code Insiders と Linux Flatpak 設定ディレクトリ、Unix 環境での無関係な Python 製 `pi` スクリプト除外に対応しました。
