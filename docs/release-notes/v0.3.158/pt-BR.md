- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Novidades

- **Seleção de crédito de redefinição do Codex e remoção automática de pausa**: ao redefinir a cota do Codex nas páginas de Cotas ou Arquivos de Autenticação, o diálogo de confirmação agora permite escolher qual crédito utilizar com a data de expiração de cada um; após a confirmação do servidor, a pausa (cooldown) da credencial é removida automaticamente (se a remoção falhar, o aplicativo orienta a removê-la manualmente sem consumir outro crédito).

## Correções

- **Correção das atualizações automáticas e da assinatura da WebUI independente no macOS**: o binário da WebUI independente para macOS agora conta com assinatura de código; com as atualizações automáticas ativadas, a atualização do aplicativo reinicia a WebUI automaticamente mantendo o núcleo em execução (demais plataformas e alvos continuam sendo instalados na próxima inicialização). Também foi corrigida a resolução do executável em reversões após falhas de atualização e removida a persistência de `--password` em texto simples nos argumentos de reinicialização.
- **Correção do acesso a arquivos não relacionados pelo monitor de configuração**: o monitor agora compara eventos usando os caminhos completos rastreados, evitando acessos desnecessários a arquivos não relacionados nos diretórios monitorados.
- **Correção da compatibilidade de arquitetura da cópia do Antigravity no macOS e do ZIP local ausente**: a criação da cópia isolada agora escolhe o runtime do Electron compatível com a arquitetura da instalação original do Antigravity e adiciona suporte ao Antigravity `2.42.0` no macOS Apple Silicon (ARM64). Foram adicionados avisos para execução via Rosetta ou divergência de arquitetura em cópias existentes, fallback automático para o runtime em cache caso um ZIP local selecionado seja removido e opção para restaurar a seleção automática do Electron.
- **Correção da perda de `service_tier` em aliases rápidos do Codex OAuth na compactação de Responses**: aliases rápidos do Codex OAuth (`priority` / `ultrafast`) que não compartilham nome com provedores compatíveis com OpenAI agora também correspondem às solicitações de compactação de Responses, mantendo a substituição de `service_tier` ativa.

## Melhorias

- **Diálogo completo de login OAuth para reautenticação de credenciais**: reautenticar uma credencial OAuth pelas páginas de Arquivos de Autenticação ou Cotas agora abre o diálogo unificado de login OAuth, permitindo copiar o link de autorização ou o código do dispositivo, enviar a URL de callback (nos provedores compatíveis) ou reiniciar o login — inclusive em ambientes sem abertura automática de navegador local, como a WebUI independente.
- **Atualização do núcleo CPA integrado**: o núcleo CLIProxyAPI integrado foi atualizado de `8.1.32` para `8.1.35`.
