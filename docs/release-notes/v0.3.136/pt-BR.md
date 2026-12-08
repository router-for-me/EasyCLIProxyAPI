- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- **Corrigidas falhas de renderização ao adicionar modelos personalizados e editar formulários**: eliminadas leituras tardias de eventos DOM em atualizadores de estado nas telas de modelos personalizados, regras de modelos OAuth, catálogos Codex/ZCode, TLS e colunas de uso, além de corrigir o desalinhamento de chaves ao selecionar modelos com múltiplos aliases.
- **Corrigidos bugs de estado em diálogos e interações da interface**: corrigidos o travamento do campo de novo preço de modelo como somente leitura após o primeiro caractere, a perda de resultados e reversão ao alternar modelos na verificação de saúde do provedor, a falha ao abrir o diálogo de logs na WebUI independente, estados de carregamento presos na verificação OAuth do ranking e na busca de fontes personalizadas do Antigravity, a seleção múltipla de sessões Codex presa após excluir tudo, o salvamento de subagentes ZCode após falha de carregamento e o fechamento acidental de diálogos durante a composição de IME.
- **Corrigidos problemas de dados e estabilidade em casos de borda**: resolvidas condições de corrida na migração concorrente do banco local de uso de Agents, imprecisões de borda no cálculo de duração, falhas ao analisar URLs remotas inválidas, ordenação incorreta de expiração de contas e exibição indevida de aviso de atualização local no modo remoto.

## Melhorias

- Kernel CPA integrado atualizado para `8.1.18`.
- **Experiência e detecção de atualização no aplicativo aprimoradas**: estado da página de gerenciamento de versões unificado com o status global de atualização, melhoria na comparação de versões, redefinição de estado ao trocar a fonte de download e maior compatibilidade na substituição e reversão de pacotes portáteis, com mensagens de falha mais precisas.
- **Abas de ranking de Uso de Agents refinadas**: rótulos ajustados para agrupar por modelo, fonte de Agent e detalhes por período, adicionados selos de contagem uniformes nas três abas e restauradas bordas nítidas do controle segmentado nos temas claro e escuro.

## Novidades

- **Adicionada métrica de velocidade de geração (TPS) em Uso de Agents**: nova coluna de Velocidade nas tabelas de Modelos, Fontes de Agent e Detalhes por Período em Estatísticas de Uso → Uso de Agents, exibindo TPS exato e estimado por média ponderada separadamente (com detalhes de critério e duração ao passar o mouse). Uma nova sincronização após a atualização preenche as durações das sessões locais mantendo o histórico arquivado.
