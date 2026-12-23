- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Novidades

- **Veja apenas os modelos que você usou.** Em Uso → Estatísticas de preços, selecione “Com uso” para ver os modelos com requisições nos filtros e no período atuais. Os modelos integrados sem uso ficam recolhidos por padrão e aparecem automaticamente quando usados.
- Filtre os modelos por status e origem do preço e ordene por custo estimado, número de requisições, uso de tokens ou nome. A página salva os filtros e a ordenação.
- **Oculte ou reexiba vários modelos e exclua preços manuais em lote.** Ocultar modelos não altera as estimativas de custo. A exclusão de preços manuais preserva o histórico de requisições e os preços integrados e sincronizados, mas pode alterar as estimativas de custos anteriores.

## Melhorias

- A lista de preços integrados passou de 186 para 256 entradas. Adicionamos preços para GPT-6.3 Astra, Claude Opus 5.6, Claude Sonnet 5.6, Gemini Helium e outros modelos e atualizamos 10 preços existentes.
- Atualizamos o núcleo CPA integrado de `8.1.35` para `8.1.36`.

## Correções

- A conexão do Claude Code deixou de aparecer como pendente de reparo quando `CLAUDE_CODE_AUTO_MODE_SERVER` está ausente ou definido como `1`. Reparar a conexão ou atualizar a configuração preserva essa escolha.
- A página de cotas do Antigravity agora exibe a descrição do grupo mesmo quando o provedor não retorna detalhes da cota.
- Corrigimos a subestimativa de custos das requisições ao GPT-6.1, GPT-6.2 e GPT-6.3 nos modos `fast` e `priority`.
