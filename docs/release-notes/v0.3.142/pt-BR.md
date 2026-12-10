- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- **Corrigidas falhas no gerenciamento do plugin do provedor Pi no modo CPA externo**: a verificação de atualizações, instalação, atualização, reparo e desinstalação do plugin agora funcionam ao conectar-se a uma instância CPA externa, gravando o endereço CPA externo ativo e a chave de API selecionada.
- **Corrigido conflito de credenciais antigas em `auth.json` do Pi que causava falhas de autenticação**: a inspeção de status agora detecta entradas conflitantes de `cliproxyapi` (ou `providerId` personalizado) em `auth.json` e normaliza barras finais em `baseUrl`; aplicar, reparar ou gravar o modelo base remove apenas a entrada conflitante (preservando os demais provedores) e limpa o cache de modelos.
- **Corrigido o encaminhamento do diretório de configuração personalizado do Pi e a perda de detalhes de erro do plugin**: os comandos do pacote do plugin e a inicialização da Pi CLI agora encaminham `PI_CODING_AGENT_DIR` quando um diretório personalizado está definido; erros com reversão preservam o motivo original da falha e o botão Aplicar exibe o indicador de carregamento durante a instalação e o reparo do Pi.

## Melhorias

- **Melhorado o isolamento de variáveis de ambiente ao iniciar a Pi CLI**: quando o Pi possui uma configuração válida gerenciada pelo EasyCLIProxyAPI, a inicialização limpa `CLIPROXYAPI_API_KEY` e `CLIPROXYAPI_BASE_URL` no terminal iniciado (incluindo o Windows Terminal) para evitar que variáveis antigas do sistema sobrescrevam `cliproxyapi.json`, mantendo intactos ambientes não configurados.
