- ソフトウェアに関する不具合やご提案がありましたら、[GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) または [Discord](https://discord.gg/PxvX4D9kgs) までお寄せください。できるだけ早く対応いたします。

## 追加

- **「Antigravity 管理」で公式版 `v2.41.1` の隔離コピー作成に対応**：Windows x64 および macOS Apple Silicon 向けに `v2.41.1` のサーバーバイナリパッチを追加しました。あわせて Windows 版では `v2.40.0` 以降に含まれる `agy-desktop-helper.exe` と `agy-desktop-rtc.exe` をディレクトリ検証で許可し、隔離コピー作成時にも自動で複製します。

## 修正

- **「Antigravity 管理」で公式版ファイル検証失敗時の表示が不正確だった不具合を修正**：最低バージョンを満たしていてもファイル検証に失敗した場合にバージョン非対応と誤表示しないよう改善し、検証失敗と具体的なエラー内容を表示するようにしました。ビルド不可時はソースバッジを警告表示にし、インストール元設定カード内にも失敗理由をインライン表示します。
