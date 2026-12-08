- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- **Corrigida a perda de prioridade e peso de roteamento da ponte ACP após reinicializações e sincronizações de modelos**: a atualização do provedor ACP gerenciado (`ecpa-antigravity-acp`) agora faz mesclagem no local tanto no formato v8 quanto no legado do `config.yaml`, preservando prioridade, peso, campos personalizados e posição na lista; se nenhuma conta estiver pronta durante a restauração ao iniciar, a entrada é apenas desativada com a lista de modelos vazia em vez de removida (desativar a ponte manualmente continua removendo a entrada).
- **Corrigida a ausência de favicons e ícones de atalho na WebUI independente**: adicionados os recursos de `favicon` e ícones de toque móvel com acesso sem login, garantindo a exibição correta do ícone do aplicativo nas abas do navegador e ao adicionar à tela inicial.

## Novidades

- **Adicionado o cartão «Token global do GitHub» e unificada a autenticação da API do GitHub**: incluído o cartão **Token global do GitHub** em **Configurações → Serviço e acesso** e atualizado o campo equivalente em **Gerenciamento de Configuração → Servidor** com alternância de exibição e atalho para criar um token pessoal sem escopos. A loja de plugins, atualizações do painel, lista de versões do núcleo CPA, catálogo de modelos Codex e importação em nuvem de palavras sensíveis agora compartilham `server.github-token` (com prioridade sobre `GITHUB_TOKEN` e envio restrito a `https://api.github.com`), ajudando a evitar o limite anônimo de 60 requisições por hora.
