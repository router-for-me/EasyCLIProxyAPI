- ソフトウェアに関する不具合やご提案がありましたら、[GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) または [Discord](https://discord.gg/PxvX4D9kgs) までお寄せください。できるだけ早く対応いたします。

## 修正

- **`systemd` などのプロセス管理下でのスタンドアロン WebUI 自動更新失敗を修正**：Linux / macOS 版スタンドアロン WebUI（`ecpa-web`）の自己更新を、インプレースでのアトミック置換と同一 PID の `execve` リロード方式に変更しました。置換前に `--version` 検証を行い、起動または受け入れ検証に失敗した場合は自動でロールバックされます。`systemd` 標準の `KillMode=control-group` により更新プロセスが終了される問題を防ぎ、サービスは `active (running)` と連続したログを維持します（`v0.3.134` 以降へのアップグレード後に有効になり、暫定的に `KillMode=process` へ変更していた設定は更新後に既定へ戻せます）。また、読み取り専用のインストール先では更新確認時点で事前に案内するようになり、公式 `systemd` サービス雛形の `ReadWritePaths` に既定で `/opt/ecpa` を含めました。
- **Linux ラッパースクリプト経由のクライアント検出とデスクトップ再起動を改善**：VS Code および DeepSeek Harness CLI のラッパースクリプトを辿ってインストール先を認識できるようになり、Linux デスクトップアプリの停止・アカウント切替時のプロセス判定と、macOS で `.app` バンドルを再起動する際の対象解決を修正しました。

## 追加

- **Linux で Codex Desktop の検出とライフサイクル管理に対応**：デスクトップ版が Linux 上の Codex Desktop（`.desktop` エントリ、AppImage、Flatpak、Nix、一般的なインストール先。ブラウザの WebApp ショートカットは除外）を検出できるようになり、バージョン取得、パネルからの再起動、アカウント切替時の自動再起動に対応しました。

## 改善

- **同梱 CPA コアを更新**：同梱の CLIProxyAPI コアを `8.1.16` から `8.1.17` に更新しました。
