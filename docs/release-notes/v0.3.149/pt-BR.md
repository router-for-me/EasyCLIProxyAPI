- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Novidades

- **Criação de cópia isolada do Antigravity compatível com versões mais recentes acima da versão mínima**: a instalação oficial do Antigravity não fica mais restrita a uma lista fixa de versões. Qualquer versão igual ou superior à mínima (`v2.35.1` no Windows e macOS Apple Silicon; `v2.36.0` no macOS Intel) pode ser usada para gerar a cópia isolada, escolhendo automaticamente o layout de patch compatível mais recente e validando a estrutura binária do servidor antes da gravação (no Windows, versões conhecidas continuam validando SHA-256, enquanto versões mais novas ignoram o resumo fixo mantendo as verificações de integridade do diretório).

## Melhorias

- **Status da origem e botão de criação refinados em Antigravity**: a inspeção da origem agora exibe a versão detectada e a versão mínima exigida em vez de listar todas as versões fixas, e o botão superior «Criar cópia isolada» também fica desabilitado quando a plataforma não é compatível ou quando a cópia isolada já está em execução.
