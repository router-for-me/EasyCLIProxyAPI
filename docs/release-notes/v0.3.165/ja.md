- ソフトウェアに関する不具合やご提案がありましたら、[GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) または [Discord](https://discord.gg/PxvX4D9kgs) までお寄せください。できるだけ早く対応いたします。

## 改善

- **スタンドアロン WebUI で更新できない理由がわかるようになりました。** 「バージョン管理」で新版が見つかっても、インストール先またはその `cpa-core` サブディレクトリに書き込めず「今すぐ更新」が表示されない場合、アプリのカードに該当パスを表示します。読み取り専用の場合と実行ユーザーに書き込み権限がない場合を区別し、コアの更新は引き続き個別に設定できます。
- Linux では警告から[トラブルシューティングガイド](https://github.com/router-for-me/EasyCLIProxyAPI/blob/main/docs/headless-webui.md#webui-update-permissions)を開き、ディレクトリの権限と systemd の `ReadWritePaths` を確認できます。サービスの設定を変更したら、サービスを再起動して「更新を確認」をもう一度選択してください。
