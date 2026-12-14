- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- **Corrigido o filtro automático para credenciais com problema ao abrir a página**: abrir Arquivos de Credenciais pela barra lateral agora exibe todas as credenciais por padrão mesmo quando há contas exigindo novo login, e o botão no aviso superior alterna com um clique entre contas com problema e todas as credenciais.
- Corrigida a indentação da lista vazia (`[]`) ao remover o último alias de modelo de um canal, mantendo a configuração YAML válida e editável.

## Novidades

- **Opção para desativar a abertura automática de links OAuth na WebUI independente**: adicionado o seletor «Link de login» no topo da página de Login OAuth para alternar entre abrir no navegador atual ou apenas copiar manualmente (salvo localmente). Quando desativado, o login OAuth, a autorização de plugins, o novo login de credenciais e o Modo Fácil exibem o link sem abrir uma nova aba automaticamente, corrigindo também a abertura manual do link no diálogo OAuth de plugins nesse modo.
