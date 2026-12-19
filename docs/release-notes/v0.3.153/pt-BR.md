- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- **Corrigida a falta de diagnóstico de configuração quando o núcleo CPA embutido falha ao iniciar**: quando o núcleo local falha na inicialização, o diagnóstico de configuração mascarado é extraído do log mais recente e exibido no diálogo «Falha ao iniciar o núcleo» com atalho direto para «Gerenciamento de configuração» (além do botão «Abrir pasta de configuração» na versão desktop), e o painel de status do núcleo exibe os detalhes diretamente.
- **Corrigido o fechamento do diálogo de Verificação dos modelos quando cliques são interceptados em alguns WebViews**: na página «Acesso à API», os botões de fechar agora contam com fallback por pressionamento e liberação do ponteiro no próprio botão caso o clique seja interceptado, mantendo o suporte a teclado e tecnologias assistivas.
- **Corrigidas colisões e perdas de observações entre rotas que compartilham a mesma chave de API**: rotas distintas com a mesma chave de API não herdam mais observações umas das outras (mantendo fallback apenas para entradas antigas sem hash de registro), e alterações de prioridade ou movimentação no roteamento migram as observações junto com cada rota.
- **Corrigidas a correspondência de CIDR de proxy confiável na WebUI independente e a detecção de proxy SOCKS no Linux KDE**: a WebUI independente agora normaliza CIDRs IPv6 mapeados para IPv4 (como `::ffff:x.x.x.x`) ao analisar e validar endereços, e entradas SOCKS sem esquema no KDE em Linux passam a usar `socks5://` por padrão em vez de HTTP.
- Corrigidos o estouro horizontal de nomes longos de plugins no diálogo de confirmação de desinstalação (que comprimia o botão de fechar) e o dimensionamento incorreto de linhas de filtro quebradas na página «Arquivos de autenticação».

## Melhorias

- **Atualização do núcleo CPA embutido**: o núcleo CLIProxyAPI empacotado foi atualizado de `8.1.29` para `8.1.31`.
- **Aprimorada a validação e edição de regras RE2 de termos sensíveis**: «Gerenciamento de configuração» e a página «Termos sensíveis» agora validam expressões RE2 antes de salvar (sinalizando linhas inválidas em linha e saltando para o campo correspondente no modo visual), a página «Termos sensíveis» passou a incluir o editor de substituição por padrões RE2, e as regras na nuvem do Antigravity ganharam substituição para `Follow Microsoft content policies.`.
