- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- **Sincronização de status e contagem no Ranking da Comunidade**: corrigido o atraso nos totais do cabeçalho em relação ao painel Participação e Sincronização após novos usos ou envios agendados, e adicionado fallback para `response_model` quando `model` estiver ausente ou `unknown` para evitar perdas na contagem. Também foi corrigido o aviso localizado para `leaderboard_unavailable`, mantendo o status local atualizado caso a atualização manual do ranking falhe.
- **Layout de cotas em Arquivos de autenticação**: corrigidos os breakpoints de colunas em contêineres estreitos e o dimensionamento de linhas informativas; entradas sem porcentagem não exibem mais barra de progresso vazia nem traço de espaço reservado, e o truncamento de detalhes longos foi removido.

## Melhorias

- **Exibição e resiliência de sincronização do Ranking da Comunidade**: o cabeçalho agora indica claramente «Hoje (UTC)» e o painel de gerenciamento explica a filtragem do catálogo oficial e o atraso de atualização na nuvem; unidades de tokens e requisições foram unificadas para `K / M / B / T` em todos os idiomas; os ícones de cliente de envio voltaram ao lado dos participantes com visual atualizado; adicionados agrupamento de requisições simultâneas, pausa por `Retry-After` e recuperação por envio manual para vagas temporariamente desativadas.
- **Proteção de reconstrução da cópia do Antigravity**: bloqueada a reconstrução da cópia isolada do Antigravity CPA enquanto ela estiver em execução para evitar sobrescrever arquivos ativos, e ao abrir a pasta da cópia no macOS o pacote do aplicativo agora é revelado diretamente no Finder.

## Novidades

- **Suporte ao macOS Apple Silicon para cópia isolada do Antigravity CPA**: adicionada a construção em um clique da cópia isolada do Antigravity CPA no macOS Apple Silicon em Agentes → Antigravity, compatível com o Antigravity `2.35.1`, `2.35.2` e `2.36.0` instalados, com montagem do Electron verificada por checksum, aplicação de patches e verificação de assinatura local (macOS Intel ainda não é suportado).
