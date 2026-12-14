- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- **Diálogo de verificação de saúde responsivo em verificações em lote**: otimizadas as atualizações de estado e a renderização das linhas no diálogo de verificação de modelos em Acesso e Roteamento para manter a interface fluida em listas grandes.
- **Remoção de cartões duplicados na Loja de Plugins entre fontes**: entradas do registro em destaque do ECPA (que já possui aba própria) foram retiradas da aba da Loja de Plugins, e duplicatas entre fontes agora são agrupadas por repositório sem unir plugins distintos de monorepositórios.
- Corrigida a análise de streaming na verificação de saúde dos provedores para SSE `data:` multilinha, quebras `\r`/`\r\n`, SSE com UTF-8 BOM e sequências de texto JSON (delimitadas por `0x1e`), reduzindo falsos positivos de falha.
- Preservados espaços e tabulações no início ou fim dos nomes no seletor de caminhos do servidor, evitando abrir outro diretório ao selecionar pastas reais terminadas em espaço.

## Melhorias

- **Opção `management.allow-remote` habilitada por padrão nos modelos de configuração do CPA integrado**: configurações novas ou sem valor explícito passam a usar `true` (valores explícitos existentes são preservados e o acesso remoto continua exigindo a chave de gerenciamento do núcleo).
- Exportações de uso agora gravam em arquivo temporário no mesmo diretório com sincronização em disco e substituição atômica, evitando truncar exportações anteriores ou deixar arquivos parciais em caso de erro.

## Novidades

- **Núcleo CPA integrado atualizado para `8.1.25`**.
- **Melhorias no gerenciamento do Antigravity**: adicionados limite de contexto de execução do Orchestrator e opção «Apenas Orchestrator» por modelo, sincronização unidirecional da configuração global de MCP (`mcp_config.json`) e sincronização de projetos (`config/projects`), suporte a macOS Intel na criação de cópia isolada em um clique, além de tokens de saída e status no diagnóstico de chamadas.
- **Níveis `Fast` e `Ultrafast` expostos em todos os modelos do catálogo gerenciado do Codex**: os metadados de velocidade retornados pelo núcleo são preservados e todos os modelos do catálogo Codex gerado incluem `Fast` (`priority`) e `Ultrafast`.
- Os registros de uso agora persistem `session_id` e `parent_session_id` e os retornam nas consultas de detalhes de uso.
- Traduções em português do Brasil (`pt-BR`) concluídas para a Troca de Contas e itens de interface adicionados recentemente.
