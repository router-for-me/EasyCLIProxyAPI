- Se você tiver dúvidas, sugestões ou encontrar algum problema no software, envie seu feedback pelo [GitHub Issues](https://github.com/router-for-me/EasyCLIProxyAPI/issues) ou pelo [Discord](https://discord.gg/PxvX4D9kgs) e responderemos o mais rápido possível.

## Correções

- **Corrigida a exibição de identificadores internos `MODEL_*` para modelos Antigravity no Uso de Agentes**: os enums internos `MODEL_*` do Antigravity agora são detectados e filtrados para resolver primeiro o nome real do modelo a partir do banco nativo de conversas, e os arquivos locais existentes de uso do Antigravity com registros `MODEL_*` são automaticamente reenfileirados para nova varredura.

## Novidades

- **Adicionada a configuração da chave de gerenciamento do núcleo em «Serviço e conexão»**: adicionada a linha «Chave de gerenciamento do núcleo» (`management.secret-key`) em **Configuração rápida → Serviço e acesso → Serviço e conexão**, com visualização mascarada, exibição e cópia sob demanda, geração de chave segura e alteração para instâncias CPA locais integradas e remotas externas, além de aviso de substituição em um clique quando a chave padrão legada `123456` for detectada.
