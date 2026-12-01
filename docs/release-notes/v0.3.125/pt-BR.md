- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- **Layout da página de plugin ao abrir diretamente**: corrigida a ausência de estilos do contêiner por carregamento sob demanda ao abrir uma página incorporada de plugin diretamente sem visitar antes a página de Plugins, garantindo exibição correta em altura total imediatamente.
- **Ícones de plugins em cache desaparecendo**: corrigido o problema em que logotipos de plugins já em cache ficavam ocultos após a montagem ou ao retornar à página. Plugins instalados sem ícone local agora recorrem ao logotipo da loja de plugins, e o botão Atualizar tenta recarregar apenas ícones que falharam sem ocultar os já carregados.
