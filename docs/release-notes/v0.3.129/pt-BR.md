- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- **Chamadas de ferramentas do cliente e conversas longas no ACP nativo**: corrigido o modo não bloqueante herdado por sockets MCP locais no macOS (que causava perda de quadros ou HTTP 502), evitado conflito entre o argumento `toolSummary` declarado pelo cliente e o Antigravity CLI oficial, e aceito o marcador `thought_signature` inserido pelo CPA na validação de histórico. Respostas vazias após o retorno de uma ferramenta agora tentam uma continuação limitada, e o limite de corpo e prompt do ACP passou de 1 MiB para 16 MiB (o limite de resposta continua em 1 MiB).
- **Limites de contexto e saída de modelos no OpenCode**: o OpenCode agora mescla as janelas de contexto em tempo de execução do CPA e o catálogo externo de capacidades, gravando `limit.context` (padrão `500000`) e `limit.output` (padrão `128000`, limitado ao contexto efetivo) em `opencode.json` e preservando valores positivos definidos pelo usuário para evitar compactação precoce em modelos personalizados.
- **Estouro de textos na interface em português (pt-BR)**: encurtados rótulos longos em Uso, Preços, Gerenciamento de dados, Gestão de versões, Configuração rápida e busca de credenciais para evitar sobreposição em colunas estreitas e cortes em botões.

## Melhorias

- **Atualização do núcleo CPA integrado**: atualizado o núcleo CLIProxyAPI empacotado de `8.1.12` para `8.1.13`.
- **Filtro de cotas por provedor e por plugin**: as páginas de Cotas e Credenciais agora compartilham a mesma barra de abas em pílulas, exibindo uma aba própria com logotipo e contagem para cada provedor integrado e cada plugin em vez de agrupá-los em uma única aba; clicar novamente na aba ativa volta para «Todos».

## Novidades

- **Integração do cliente StepCode e estatísticas de uso**: adicionado o StepCode aos clientes locais com aplicação e restauração da configuração nativa (detecção automática do aplicativo no Windows e macOS; reinicie o StepCode e abra uma nova sessão após aplicar), além da importação de logs locais de sessão do StepCode em Uso dos agentes com deduplicação por modelo.
- **Regras de prompt do Antigravity no ACP nativo**: novas sessões ACP nativas agora aplicam as regras configuradas em `oauth.providers.antigravity.sensitive-words`, `sensitive-words-replace` e `sensitive-patterns-replace` às instruções de sistema/desenvolvedor (desativadas por padrão; mensagens do usuário, descrições e resultados de ferramentas não são alterados).
