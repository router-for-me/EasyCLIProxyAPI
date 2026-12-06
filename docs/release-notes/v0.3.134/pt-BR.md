- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- **Corrigida a falha na autoatualização do WebUI independente sob `systemd` e outros supervisores de processo**: o WebUI independente (`ecpa-web`) no Linux e macOS agora realiza substituição atômica no local seguida de recarga via `execve` com o mesmo PID, executando uma verificação `--version` antes da troca e revertendo automaticamente em caso de falha na inicialização ou validação. O serviço permanece `active (running)` com logs contínuos sem ter o processo de atualização encerrado pelo `KillMode=control-group` padrão do `systemd` (passa a valer nas atualizações a partir da `v0.3.134`; unidades alteradas temporariamente para `KillMode=process` podem voltar ao padrão após atualizar). Diretórios de instalação somente leitura agora são avisados já na verificação de atualizações, e o modelo oficial de serviço `systemd` passou a incluir `/opt/ecpa` em `ReadWritePaths` por padrão.
- **Melhoria na detecção de clientes com scripts wrapper no Linux e no reinício de aplicativos desktop**: a detecção agora acompanha scripts wrapper de inicialização para VS Code e DeepSeek Harness CLI no Linux, aprimora a correspondência de processos ao encerrar aplicativos ou alternar contas e corrige o direcionamento de pacotes `.app` ao reiniciar clientes no macOS.

## Novidades

- **Suporte à detecção e ao ciclo de vida do Codex Desktop no Linux**: o aplicativo desktop agora detecta o Codex Desktop no Linux em entradas `.desktop`, AppImage, Flatpak, Nix e diretórios padrão de instalação (ignorando atalhos WebApp de navegador), com suporte à leitura de versão, reinício pelo painel e reinício automático do cliente ao alternar contas.

## Melhorias

- **Núcleo CPA integrado atualizado**: atualizado o núcleo CLIProxyAPI empacotado de `8.1.16` para `8.1.17`.
