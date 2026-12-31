- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- Corrigimos o retrocesso do indicador de progresso e a exibição incorreta da versão pendente durante atualizações manuais. Após a instalação manual do núcleo, a versão que estava na fila não será instalada na próxima inicialização, mesmo se o novo núcleo não reiniciar.

## Melhorias

- Atualizações manuais têm prioridade sobre verificações e downloads em segundo plano. As atualizações já salvas permanecem na fila e as instalações em andamento continuam sem interrupção.
- O núcleo CPA integrado foi atualizado para a versão 8.1.43.

## Novidades

- **Novas conexões do z.ai Coding Plan usam o Codex Responses por padrão.** O Codex oferece sete níveis de raciocínio para GLM-5.2, GLM-5.3 (incluindo Flash e FlashX) e GLM-5.4. O padrão é `max` e a intensidade efetiva depende do modelo.
- As conexões existentes via Chat Completions continuam funcionando, mas podem oferecer menos níveis. Se aparecer um aviso ao abrir Acesso à API, adicione a chave de API novamente em z.ai Coding Plan e teste a nova conexão antes de excluir a antiga.
- **O Antigravity CLI (agy) agora aceita vários modelos.** Escolha o modelo padrão em Configuração de agentes e aplique as configurações. Após iniciar o agy, use `/model` para alternar entre os modelos disponíveis para essa chave de API.
- Após a configuração, copie os comandos de inicialização para PowerShell ou Bash / Zsh e execute-os em um terminal no diretório do projeto. Os comandos copiados contêm a chave de API completa. Não os compartilhe.
