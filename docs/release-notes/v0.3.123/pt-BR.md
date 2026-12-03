- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- Corrigido o problema em que edições manuais de endereço ou porta no `config.toml` (incluindo UTF-8 BOM e `localhost`) não sincronizavam com o núcleo CPA integrado, não reiniciavam o núcleo ou eram sobrescritas.
- Corrigida a reinicialização inesperada da verificação de integridade do núcleo causada por atualizações de modelos em segundo plano ou eventos de configuração de agentes, preservando a cadeia completa de erros e mensagens de tempo limite nas falhas de sonda.
- Corrigida a impossibilidade de desconectar o Codex e outros agentes compatíveis (exceto Pi) quando a configuração precisa de reparo, não é reconhecida como conectada ou usa OAuth nativo.
- Corrigidos o deslocamento de layout ao abrir menus suspensos, a perda de posição de rolagem ao atualizar opções, a transparência de cabeçalhos fixos ao rolar, o estilo da caixa de atualização automática e a ausência da versão atual em Gerenciamento de versões no WebUI independente (`ecpa-web`).

## Melhorias

- **Núcleo CPA integrado atualizado para 8.1.10**.
- **Chaves padrão aleatórias e senha independente do WebUI**: novas instalações do CPA integrado agora geram chaves aleatórias fortes em vez de `123456` (configurações antigas podem ser substituídas com um clique, além de visualizar e copiar a chave de gerenciamento do núcleo em Configuração rápida). O WebUI independente passa a usar senha própria, separada da chave de gerenciamento do CPA: na primeira execução, uma senha aleatória forte é gerada, exibida uma vez na saída padrão e salva com hash em `[webui]` no `config.toml`; ela pode ser alterada na interface ou redefinida via `--password` / `ECPA_WEB_PASSWORD`, encerrando imediatamente as demais sessões.
- Cabeçalhos das páginas com abas unificados, estado de expansão dos grupos da barra lateral e submenus de plugins persistido, e melhorias visuais nas configurações de plugins, estados de conexão em Configuração de agentes, alinhamento de Serviço e acesso e layout da página de login OAuth.

## Novidades

- **Atualização automática no app para o WebUI independente**: versões portáteis do `EasyCLIProxyAPI-web` para Linux / macOS / Windows agora podem atualizar online em Gerenciamento de versões e reconectar automaticamente (Docker, instalações não portáteis e atualização a partir de versões anteriores ainda exigem substituição manual).
- **Configuração unificada em `config.toml [webui]` e segurança de login**: as configurações do WebUI independente foram unificadas em `[webui]` no `config.toml`, permitindo editar IP/porta em Configuração rápida → Serviço e acesso (aplicado após reiniciar o `ecpa-web`), junto com login persistente de 30 dias (padrão de 12 horas) e CIDRs confiáveis de proxy reverso. O antigo `webui.toml` não é mais lido automaticamente—migre as configurações para `[webui]` ou use parâmetros de inicialização.
- **Recuperação por YAML local**: quando a API de gerenciamento do CPA integrado estiver inacessível devido a uma chave inválida ou com hash no YAML, agora é possível editar diretamente o `config.yaml` local em Gerenciamento de configuração para ativar o controle remoto e definir uma nova chave em texto simples.
- Quando o núcleo CPA integrado escuta em `0.0.0.0` ou `::`, a página inicial exibe o endereço completo de escuta e permite alternar a cópia entre os endpoints **LAN** e **Local**.
