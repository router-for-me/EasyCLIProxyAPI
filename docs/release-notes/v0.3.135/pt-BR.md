- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- **Maior confiabilidade na sincronização e no reparo de sessões do Codex com rollouts compactados e deslocamentos de histórico**: a varredura de sessões, a edição de contexto e o reparo de metadados do Codex agora oferecem suporte a arquivos `.jsonl.zst` compactados em Zstd, mantendo o caminho lógico `.jsonl` em `threads.rollout_path` no SQLite. Ao regravar sessões, os deslocamentos de bytes nos bancos de projeção `thread_history` também são atualizados respeitando bloqueios de gravação e backups.
- **Sincronização automática do uso local de agentes desativada por padrão**: quando nenhum intervalo foi salvo explicitamente, a sincronização em segundo plano do uso local de agentes passa a vir desativada por padrão. Nesse modo, abrir a página (inclusive na primeira visita ou após limpar o histórico) não dispara verificações automáticas — use "Sincronizar agora" ou o botão de atualizar no topo (intervalos salvos manualmente antes da atualização são preservados).

## Novidades

- **Editor de prompt do sistema para o StepCode**: o editor compartilhado de prompts do sistema foi habilitado para o StepCode nas configurações padrão e integradas de agentes, sincronizando a `baseUrl` gerenciada de `cpa-gui` em `models.json` com o proxy local de prompts. As regravações preservam as seções dinâmicas de workspace, skills, ambiente e diretório atual, normalizam quebras de linha CRLF e ignoram chamadas auxiliares de compactação e otimização de prompt.
- **Declaração de busca na web independente para o provedor gerenciado do Codex**: ao configurar o Codex com o proxy local, `supports_standalone_web_search = true` é gravado automaticamente em `model_providers.cpa-gui`, sendo restaurado com precisão conforme o backup ao reverter a configuração original.
- **Aviso quando a verificação automática de uso local de agentes está ativada**: no modo local, se algum intervalo automático estiver ativo, um aviso único e dispensável é exibido no topo do aplicativo com ações rápidas para "Desativar sincronização automática" e "Abrir configurações", além de um lembrete fixo em Uso de agentes → Armazenamento do uso dos agentes recomendando sincronização manual ou um intervalo maior para reduzir o uso de disco e CPU.

## Melhorias

- **Otimização ampla de desempenho no frontend e no backend**: o frontend passou a carregar sob demanda os pacotes de idioma, estilos por página, o editor CodeMirror e papéis de parede do tema anime. O backend adiciona agregações de uso de 30 minutos com consultas indexadas, leitura em streaming de JSONL/rollouts com sincronização incremental paralela, transferências em streaming para proxy e atualizador, além de cache de contas e cotas para inicialização e navegação mais ágeis.
