- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- **Corrigida a exibição de nomes salvos na lista de sessões do Codex**: quando uma sessão possui tanto um nome salvo quanto um título original, a lista agora prioriza o nome salvo e só recorre ao título quando nenhum nome estiver definido.
- **Corrigida a promoção de chats laterais anexados do Codex para a barra lateral principal após a sincronização**: a sincronização de sessões não preenche mais chats laterais vinculados a uma conversa pai no catálogo raiz local e limpa automaticamente entradas locais inseridas antes, mantendo a sincronização do provedor, o vínculo com a conversa pai, o histórico de mensagens e as entradas remotas do catálogo.
- **Corrigida a omissão de sessões do Antigravity executadas no Orca em Uso de Agentes**: agora são descobertos e contabilizados os slots em `agy-sessions` nos diretórios padrão de dados do Orca no macOS, Linux e Windows (exceto o raro caminho alternativo entre unidades diferentes no Windows).
