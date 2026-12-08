- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- **Corrigida a contagem duplicada nos totais de uso por escrita concorrente**: a sincronização das tabelas agregadas de uso foi serializada em uma transação de escrita imediata com nova verificação do checkpoint, evitando contagem dupla entre consultas paralelas e coleta em segundo plano; bancos existentes reconstroem os agregados automaticamente após a atualização.
- **Corrigidos problemas de layout e de cabeçalhos com abas**: restaurados o layout flex e a ordem de estilos no resumo de uso e em páginas secundárias, eliminando trepidação vertical na rolagem, corte na borda direita das abas horizontais e quebras desalinhadas em janelas estreitas.

## Melhorias

- **Barra lateral recolhida aprimorada com menus flutuantes**: refinados o alinhamento da barra de ícones e o controle de foco no modo recolhido, adicionando menus flutuantes ao passar o mouse ou clicar nos grupos para acessar subpáginas e plugins instalados com suporte às setas e `Esc`.

## Novidades

- **Adicionado o ranking de Custo Total e a faixa horária local no Ranking da Comunidade**: incluída a aba **Custo Total** (gasto estimado em USD pelos preços de referência do catálogo oficial), atualizada a descrição dos pesos da pontuação geral (40 uso / 28 confiabilidade / 18 responsividade / 14 eficiência de cache) e exibido o intervalo correspondente no fuso horário local na dica de Hoje (UTC).
