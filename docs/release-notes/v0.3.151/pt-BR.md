- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- **Corrigido o bloqueio de botões no diálogo de Verificação dos modelos durante a descoberta da lista**: na página «Acesso à API», os botões de verificação individual e em lote não ficam mais desabilitados enquanto a lista de modelos está carregando ou lenta, permitindo testar imediatamente os modelos já configurados. A descoberta de modelos agora conta com tempo limite e cancelamento automático ao fechar o diálogo ou trocar de chave, e os cliques de verificação e fechamento são tratados na fase de captura para evitar interceptação por propagação de eventos.

## Melhorias

- **Atualização do núcleo CPA embutido**: o núcleo CLIProxyAPI empacotado foi atualizado de `8.1.27` para `8.1.29`.
