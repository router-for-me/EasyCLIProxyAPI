- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- Corrigidos falsos positivos na detecção de agentes no Windows envolvendo stubs de `Microsoft\WindowsApps`, `copilot-shim` do VS Code, `Scripts\pi.exe` do Python e o executável GUI do OpenCode Desktop (passando a resolver primeiro o `opencode-cli.exe` integrado quando disponível).

## Melhorias

- **Busca ampliada de CLIs**: adicionada varredura automática para mise, asdf, n, nvm, fnm (incluindo diretórios de alias padrão no Windows), Scoop, Yarn, pnpm, Go e diretórios de usuário do Python; inicializações GUI no macOS e Linux agora incluem o `PATH` do shell de login, e o `PATH` do Registro do Windows expande variáveis de ambiente aninhadas.
- **Mais caminhos dedicados de instalação e configuração**: adicionados caminhos padrão e por variáveis de ambiente para Claude Code, instalador independente do Codex no Windows, OpenCode (`OPENCODE_INSTALL_DIR` e `XDG_BIN_DIR`), Antigravity CLI (`~/.gemini/bin`), VS Code Copilot (fallback em diretórios padrão do aplicativo), Kimi Code, Grok Build e Pi, além de suporte a perfis de configuração do Oh My Pi.
- **Detecção aprimorada do Claude Desktop**: adicionado suporte no Windows para Squirrel, Program Files, Registro, pacotes MSIX/AppX ampliados e diretórios de dados; no Linux, adicionada detecção por diretório de dados com fallback para `~/.config` do host em ambientes Flatpak.
