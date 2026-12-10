- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- **Corrigidos travamentos nas verificações de saúde de modelos e provedores**: a gravação dos resultados das sondagens passou a ser assíncrona e foram adicionados limites de tempo e cancelamento em grupo no backend, interrompendo rapidamente sondagens em andamento ao parar a verificação ou fechar o painel.
- **Modelos expostos mantidos visíveis na tela inicial e em Saúde dos Modelos durante o resfriamento**: quando o núcleo omite temporariamente modelos em resfriamento de `/v1/models`, as configurações ativas de modelos de API e os modelos registrados de credenciais habilitadas mantêm esses itens visíveis, preservando estados desabilitados, regras de exclusão, aliases, maiúsculas/minúsculas e prefixos (modelos de API fornecidos apenas por padrões implícitos ainda dependem da lista do núcleo).
- **Corrigido o contraste de superfícies secundárias e do bloco de créditos de cota em temas escuros**: contêineres secundários no modo escuro agora seguem a cor suave de superfície do tema ativo em vez de um fundo preto fixo (adequado a Azul Meia-Noite, Grafite, Carvão Quente e temas escuros personalizados), e o espaçamento interno do bloco de saldo Credit e vencimentos de redefinição nos cartões de cota foi restaurado.

## Melhorias

- Núcleo CPA integrado atualizado para `8.1.20`.

## Novidades

- **Seção de patrocinadores na página de Acesso à API**: busca a lista remota com cache local e opção de recolher, ocultando-se automaticamente quando desativada ou indisponível.
