- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- **Resgate prioritário do crédito de redefinição Codex mais próximo de expirar**: corrigido o resgate manual de créditos de redefinição do Codex que não especificava `credit_id` e dependia da ordem padrão do servidor; agora a lista de créditos disponíveis é atualizada antes do resgate para consumir primeiro o crédito com vencimento mais próximo.

## Melhorias

- **Nova topologia de roteamento em tempo real**: a visualização de roteamento ao vivo foi redesenhada em três colunas (Clientes → Modelos → Credenciais e Provedores), exibindo taxa de requisições do último minuto, contagem de falhas e contagem regressiva de recuperação para destinos com limite de taxa ou cota esgotada.
- **Diálogo de login OAuth e atalho para plugins em destaque**: o login OAuth integrado passou para um diálogo centralizado com opção de gerar novo link (também disponível nos diálogos OAuth de plugins), os cartões tiveram a altura alinhada com prévia de contas em linha única e foram adicionados atalhos diretos para «Plugins em destaque do ECPA» no banner inicial e ao final da grade.
- **Atualização do núcleo CPA embutido**: núcleo CLIProxyAPI embutido atualizado de `8.1.10` para `8.1.11`.

## Novidades

- **Ranking da Comunidade**: adicionados os quadros Geral, Uso, Reuso de Cache, Confiabilidade e Latência TTFT em «Estatísticas de Uso → Ranking da Comunidade» (períodos Hoje, Ontem, Semana Passada, Mês Passado, Este Ano e Todo o Período, disponível no app desktop e no WebUI independente). Vincule sua vaga via GitHub OAuth para participar (requer CPA `v8.1.0` ou superior com `server_id`); o envio agendado começa desativado por padrão, permitindo enviar manualmente pelo cabeçalho ou ativar o agendamento para escolher predefinições rápidas ou qualquer intervalo entre 30 segundos e 24 horas.
