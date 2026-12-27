- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- **Atualização e recarga seguras de chaves de API de clientes**: corrigidos problemas ao editar, rotacionar ou importar chaves YAML na inicialização que podiam manter chaves revogadas ou limpar a autenticação indevidamente. Chaves numéricas e booleanas sem aspas preservam sua grafia original, entradas legadas de `auth.providers.config-api-key` são migradas automaticamente e a autenticação só é removida quando uma lista vazia `[]` é definida explicitamente.
- **Mascaramento do modo de privacidade**: corrigido o mascaramento de IDs curtos, emojis/caracteres Unicode e identificadores que começam ou terminam com `@`. As credenciais em URLs de proxy são protegidas primeiro, e nomes de arquivos de credenciais sem `account_id` também são mascarados na lista e no painel de detalhes.
- **Intervalo de tempo no histórico de credenciais**: o histórico agora usa os horários reais da primeira e da última requisição, exibe corretamente históricos com apenas uma requisição e mantém compatibilidade com intervalos de 30 minutos e de 1 hora em servidores antigos.
- **Tempo limite em respostas longas do ACP**: o tempo limite de geração e coleta de resposta do `session/prompt` no ACP foi aumentado de 120s para 600s (720s ao aguardar chamadas de ferramentas), evitando interrupções prematuras.
- Evitadas falhas em nomes de modelos ou caminhos do Claude com caracteres não-ASCII e preservados os modelos não editados ao salvar uma atualização parcial do catálogo do ZCode.
- Corrigida a falha ao salvar a primeira regra de exclusão de modelos OAuth quando o núcleo retorna `null`, e impedido que erros de validação do proxy reverso local limpem o estado de um proxy já em execução.

## Melhorias

- Núcleo CPA integrado atualizado para `8.1.38`.
- Mensagens comuns de erro de login e alteração de senha na WebUI independente agora seguem o idioma da interface; padronizados a caixa de seleção da tela de login e os seletores nos diálogos do Antigravity, além da inclusão de textos traduzidos que faltavam.
