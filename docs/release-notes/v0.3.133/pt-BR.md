- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- **Remoção do modo `--no-auth` no WebUI independente para evitar DNS rebinding**: por segurança, o WebUI independente (`ecpa-web`) removeu o argumento `--no-auth` e a variável de ambiente `ECPA_WEB_NO_AUTH`, mantendo a autenticação de login sempre ativa. Scripts que usavam essas opções precisam removê-las e utilizar a senha gerada automaticamente ou definir/redefinir a senha na inicialização com `--password <SENHA>` ou `ECPA_WEB_PASSWORD` (alterar a senha invalida imediatamente as sessões anteriores, e valores vazios ou apenas com espaços são rejeitados).
- **Encerramento mais confiável do grupo de processos do DeepSeek Harness no macOS / Linux**: a interrupção da árvore de processos agora envia sinais diretamente ao grupo de processos e ignora processos já encerrados, evitando falhas por chamada externa do comando `kill` ou condições de corrida no encerramento.

## Melhorias

- **Exibição de modelo mais limpa nos detalhes de requisições dos Registros de uso**: removido o selo e o texto redundante de divergência de modelo da tabela de requisições, da dica ao passar o mouse e do painel de detalhes, mantendo a exibição do nome real do modelo de resposta.
- **Núcleo CPA integrado atualizado**: atualizado o núcleo CLIProxyAPI empacotado de `8.1.15` para `8.1.16`.
