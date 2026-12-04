- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- **Sincronização da Visão geral com o período dos Registros de uso**: a Visão geral na página inicial deixou de ficar fixa nas últimas 24 horas e agora acompanha o intervalo selecionado em Registros de uso (incluindo todos os períodos predefinidos e datas personalizadas persistidas), com atualização em tempo real controlada por limite de taxa e sincronização entre abas.
- **Exclusões de modelos OAuth alinhadas à herança do núcleo**: salvar exclusões padrão de um provedor OAuth não sobrescreve mais `excluded_models` de cada credencial; regras personalizadas não vazias substituem o padrão do provedor, e limpá-las restaura a herança.
- **Integração do ZCode presa em "Precisa de reparo"**: atualizar ou reparar a configuração do ZCode agora mantém o modelo padrão selecionado em `personalModelIds` e na ordenação de modelos, faz fallback para o primeiro modelo disponível quando o anterior é removido e atualiza o modelo padrão ao desmarcá-lo no editor de catálogo.
- **Estabilidade do bridge ACP e diagnósticos**: interrompido o reenvio de requisições para outra conta em casos de permissão negada, restrição explícita de conta ou falha ambígua do upstream, encerrando as sessões afetadas; adicionado tratamento somente texto para resumos de conversa do Claude Code e erro para respostas vazias do upstream; o diagnóstico do Antigravity Manager agora usa seleção automática de ferramentas para modelos `acp/` e diferencia instalações desktop ausentes de incompatíveis.

## Melhorias

- **Núcleo CPA integrado atualizado**: atualizado o núcleo CLIProxyAPI empacotado de `8.1.14` para `8.1.15`.

## Novidades

- **Edição de `multi_agent_version` por modelo no catálogo do Codex**: adicionado seletor por modelo para `multi_agent_version` (padrão do cliente, `v2`, `v3`, `v1`, desativado, preservando outros valores herdados) no editor de catálogo do Codex, permitindo habilitar ferramentas de colaboração de subagentes para modelos personalizados no runtime Codex v2 (os padrões não mudam e a disponibilidade também depende das configurações do Codex).
- **Tradução em português do Brasil (`pt-BR`) completa**: adicionada tradução completa em `pt-BR` para o Antigravity Manager e sincronizadas as chaves de interface ausentes.
