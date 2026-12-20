- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Novidades

- **Logotipos de plugins na barra lateral**: os itens de navegação de plugins instalados agora exibem o logotipo do próprio plugin, usando o ícone padrão quando estiver ausente, falhar ao carregar ou quando o núcleo estiver parado (sem buscar logotipos remotos com o núcleo parado).

## Correções

- **Corrigido o resfriamento por modelo marcado na credencial inteira no Roteamento ao vivo**: quando apenas modelos específicos de uma credencial estão em resfriamento, o nó da credencial não é mais exibido como em descanso; em vez disso, os nós de modelo afetados mostram a quantidade de rotas em resfriamento e os detalhes com horário de recuperação na dica.
- **Corrigida a sincronização indevida do catálogo local do Codex ao atualizar o catálogo de modelos de um CPA externo**: ao conectar a um CPA externo, a atualização do catálogo de modelos agora atualiza apenas o servidor externo e ignora a sincronização do catálogo gerenciado local do Codex.

## Melhorias

- **Atualização do núcleo CPA embutido**: o núcleo CLIProxyAPI empacotado foi atualizado de `8.1.31` para `8.1.32`.
