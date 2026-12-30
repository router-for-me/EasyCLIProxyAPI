- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Melhorias

- **A WebUI independente agora explica por que não é possível atualizar o aplicativo.** Se o gerenciamento de versões detectar uma nova versão, mas ocultar o botão de atualização por não conseguir gravar no diretório de instalação ou no subdiretório `cpa-core`, o cartão do aplicativo mostrará o caminho afetado e indicará se o diretório é somente leitura ou se a conta do serviço não tem permissão de escrita. Ainda é possível configurar as atualizações do núcleo separadamente.
- No Linux, o aviso inclui um link para o [guia de solução de problemas](https://github.com/router-for-me/EasyCLIProxyAPI/blob/main/docs/headless-webui.md#webui-update-permissions) sobre as permissões dos diretórios e a opção `ReadWritePaths` do systemd. Depois de alterar a configuração do serviço, reinicie-o e verifique se há atualizações novamente.
