- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- **Corrigida a colisão de chaves dos diálogos após salvamentos consecutivos**: o diálogo de Verificação dos modelos em «Acesso à API» e os diálogos de confirmação compartilhados (como a confirmação de exclusão) usavam chaves numéricas simples que podiam colidir com os avisos flutuantes de salvamento de mesmo número. Ambos agora usam prefixos distintos, garantindo que abrir, usar e fechar esses diálogos após salvamentos consecutivos funcione corretamente.
