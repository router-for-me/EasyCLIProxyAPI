- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- **Erros de conexão e carregamento de modelos nas páginas de plugins do WebUI independente**: Adicionadas rotas autenticadas de proxy para a API local do CPA (`/v1/*`, `/v1beta/*`, `/openai/v1/*`, `/backend-api/codex/*` e `/healthz`) que encaminham os cabeçalhos de API Key do cliente em vez de retornar o HTML do frontend. As respostas agora são transmitidas em streaming sem limite total de 60 segundos nem buffer de SSE, a inicialização de plugins passa a preencher `apiBase` e preservar o cookie de sessão em requisições `same-origin` com `credentials: 'omit'`, e redirecionamentos do núcleo local são reescritos para caminhos relativos.
- **Falhas ao copiar no WebUI via HTTP na rede local**: Todas as ações de cópia do aplicativo (incluindo o cartão de conexão ao CPA na página inicial, credenciais, cotas, configurações, OAuth, plugins e uso) agora usam automaticamente um fallback compatível com preservação de foco em diálogos quando a Clipboard API assíncrona está indisponível ou bloqueada em contextos HTTP não seguros.

## Melhorias

- **Atualização do núcleo CPA integrado**: Atualizado o núcleo CLIProxyAPI integrado de `8.1.13` para `8.1.14`.
