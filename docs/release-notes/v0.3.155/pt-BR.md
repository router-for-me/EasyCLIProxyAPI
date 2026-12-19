- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- **Corrigida a falta de resposta nos botões de fechar e de confirmação dos diálogos quando cliques são interceptados**: o fallback de ponteiro antes usado apenas no diálogo de Verificação dos modelos foi estendido aos botões de fechar de todos os diálogos compartilhados e aos botões Confirmar e Cancelar dos diálogos de confirmação (como exclusão de credenciais). Quando o WebView consome o clique, pressionar e soltar o ponteiro principal sobre o mesmo botão ativo aciona a ação uma única vez sem afetar o uso por teclado ou tecnologias assistivas.
- **Corrigida a leitura de estado obsoleto da tecla `Esc` em diálogos ocupados**: a pilha de sobreposições agora consulta dinamicamente o manipulador e o bloqueio de `Esc` atuais, evitando que diálogos em processamento sejam fechados por `Esc` com base no estado inicial.
