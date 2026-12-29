- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- **Confiabilidade da coleta de uso sob carga e em segundo plano**: corrigida a perda de registros de uso causada por alta carga, oscilações de rede ou limitação em segundo plano. No macOS, uma atividade ativa evita o throttling do App Nap durante a coleta; falhas ao ler a fila ou gravar no banco são repetidas automaticamente, e mensagens já coletadas são gravadas com segurança antes de trocar de destino ou encerrar o aplicativo.

## Melhorias

- Núcleo CPA integrado atualizado para `8.1.40`.
- **Desempenho na importação da fila de uso**: reduzida a sobrecarga de análise das mensagens da fila e encurtado o tempo de bloqueio de escrita no SQLite, diminuindo o uso de recursos e a contenção de bloqueios durante importações frequentes.
- **Tempo padrão de retenção da fila de uso**: aumentado o valor padrão de `redis-usage-queue-retention-seconds` no CPA integrado de `60` para `3600` segundos, preservando automaticamente a configuração local para evitar recuo inesperado. No editor visual de configuração, o valor `0` é exibido como o padrão do núcleo de `60` segundos.

## Novidades

- **Suporte a cópias isoladas do Antigravity 2.43.0 e 2.43.1**: adicionado suporte para criar cópias isoladas do Antigravity `2.43.0` e `2.43.1` no Windows e macOS (Apple Silicon e Intel), incluindo a verificação e o empacotamento dos binários auxiliares de desktop do Windows.
