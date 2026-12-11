import type { TemplateConfigGroup, TemplateText } from './templateConfig';
import type { ReverseProxyConfig } from './reverseProxy';
import { requestTemplateGroups } from './generalTemplateFields';
import { oauthTemplateGroups } from './oauthTemplateFields';
import { payloadTemplateGroups } from './payloadTemplateFields';
export { getLanIpv4 } from './lanIpv4';

const text = (zh: string, en: string, ja: string, ptBR?: string): TemplateText => ({ zh, en, ja, ptBR });
export const settingsCategories = [
  { id: 'general', title: text('服务与访问', 'Service & access', 'サービスとアクセス', "Serviço e acesso") },
  { id: 'proxy', title: text('对外访问', 'External access', '外部アクセス', "Acesso externo") },
  { id: 'aliases', title: text('模型别名', 'Model aliases', 'モデル別名', "Aliases de modelos") },
  { id: 'routing', title: text('路由与稳定性', 'Routing & reliability', 'ルーティングと安定性', "Roteamento e confiabilidade") },
  { id: 'requests', title: text('模型与请求', 'Models & requests', 'モデルとリクエスト', "Modelos e requisições") },
  { id: 'sensitiveWords', title: text('敏感词设置', 'Sensitive words', '機密語の設定', "Palavras sensíveis") },
  { id: 'oauth', title: text('上游与凭据', 'Upstreams & credentials', '上流と認証情報', "Provedores e credenciais") },
  { id: 'diagnostics', title: text('日志与诊断', 'Logs & diagnostics', 'ログと診断', "Logs e diagnóstico") },
  { id: 'software', title: text('应用偏好', 'App preferences', 'アプリの設定', "Preferências do aplicativo") },
] as const;
export type SettingsCategory = typeof settingsCategories[number]['id'];

export const settingsTemplateGroups: Record<SettingsCategory, readonly TemplateConfigGroup[]> = {
  general: [],
  proxy: [],
  aliases: [],
  routing: [],
  requests: [...requestTemplateGroups, ...payloadTemplateGroups],
  sensitiveWords: [],
  oauth: ['oauth-common', 'oauth-codex', 'oauth-others', 'oauth-filters', 'oauth-claude', 'oauth-claude-headers', 'oauth-models', 'oauth-media']
    .map(id => oauthTemplateGroups.find(group => group.id === id)!),
  diagnostics: [],
  software: [],
};
export const allSettingsTemplateGroups = Object.values(settingsTemplateGroups).flat();
export const settingsMessages = {
  title: text('高级设置', 'Advanced settings', '詳細設定', "Configurações avançadas"),
  search: text('搜索设置', 'Search settings', '設定を検索', "Buscar configurações"),
  searchHint: text('搜索设置…', 'Search settings…', '設定を検索…', "Buscar…"),
  clearSearch: text('清空搜索', 'Clear search', '検索をクリア', "Limpar busca"),
  outboundProxyTitle: text('出站代理', 'Outbound Proxy', '送信プロキシ', "Proxy de saída"),
  outboundProxySaved: text('出站代理设置已保存', 'Outbound proxy settings saved', '送信プロキシ設定を保存しました', "Configurações do proxy de saída salvas"),
  results: text('搜索结果', 'Search results', '検索結果', "Resultados da busca"),
  noResults: text('没有找到匹配的设置，试试其他关键词。', 'No matching settings. Try another keyword.', '一致する設定がありません。別のキーワードをお試しください。', "Nenhuma configuração corresponde à busca. Tente outra palavra-chave."),
  externalUnsupported: text('非内置 CPA 不支持该功能。', 'This feature is not supported for external CPA instances.', 'この機能は外部 CPA では利用できません。', "Este recurso não está disponível para instâncias CPA externas."),
  externalRestart: text('如需重启，请在该 CPA 所在主机上操作。', 'If a restart is needed, restart CPA on its host.', '再起動が必要な場合は CPA のホストで行ってください。', "Se for preciso reiniciar, reinicie o CPA no computador em que ele está."),
  readLogs: text('查看服务器日志', 'View server logs', 'サーバーログを表示', "Ver logs do servidor"),
  emptyLogs: text('暂无日志记录。', 'No log entries.', 'ログはありません。', "Nenhum registro de log."),
  enableFileLogs: text('请先启用并保存文件日志。', 'Enable and save file logging first.', '先にファイルログを有効にして保存してください。', "Ative e salve o log em arquivo primeiro."),
  restart: text('保存后重启内核', 'Core restarts after saving', '保存後にコアを再起動', "O núcleo reinicia após salvar"),
  automatic: text('自动保存', 'Auto-save', '自動保存', "Salvamento automático"),
  dirty: text('有未保存修改', 'Unsaved changes', '未保存の変更', "Alterações não salvas"),
  nativeNetwork: text('CPA 内核', 'CPA Core', 'CPA コア', "Núcleo CPA"),
  nativeNetworkSubtitle: text(
    'CPA 内核监听地址与端口，保存后自动重启内核',
    'CPA core listen address and port; restarts the core after saving',
    'CPA コアの待受アドレスとポート。保存後にコアを再起動します',
    "Endereço e porta de escuta do núcleo CPA; reinicia o núcleo ao salvar"
  ),
  serviceAccessTitle: text('服务与连接', 'Service & Access', 'サービスと接続', "Serviço e conexão"),
  webUiNetworkTitle: text('ECPA WebUI', 'ECPA WebUI', 'ECPA WebUI', "ECPA WebUI"),
  webUiNetworkSubtitle: text(
    '本网页控制面板监听地址，保存至 config.toml 的 [webui] 段，重启生效',
    'This web panel listen address; saved under [webui] in config.toml and applied on restart',
    '本 Web コントロールパネルの待受アドレス。config.toml の [webui] に保存され再起動後に反映されます',
    "Endereço de escuta deste painel web; salvo em [webui] no config.toml e aplicado ao reiniciar"
  ),
  webUiPasswordTitle: text('ECPA WebUI 登录密码', 'ECPA WebUI Login Password', 'ECPA WebUI ログインパスワード', "Senha de login do ECPA WebUI"),
  webUiPasswordSubtitle: text(
    '打开本网页控制面板的登录密码，哈希保存至 config.toml 的 [webui] 段',
    'Login password for this web panel; stored hashed under [webui] in config.toml',
    '本 Web コントロールパネルのログインパスワード。config.toml の [webui] にハッシュ保存されます',
    "Senha de login deste painel web; salva com hash em [webui] no config.toml"
  ),
  webUiPasswordHelp: text(
    '用于保护 ECPA WebUI（ecpa-web）本身的访问权限，与 CPA 内核管理密钥及 API 鉴权密钥相互独立。修改后其他旧登录会话将自动失效。',
    'Protects access to ECPA WebUI (ecpa-web) itself, separate from the CPA core management key and API keys. Changing it invalidates other existing browser sessions.',
    'ECPA WebUI（ecpa-web）自体へのアクセスを保護します。CPA コア管理キーや API 認証キーとは独立しており、変更すると既存の他セッションは無効になります。',
    "Protege o acesso ao próprio ECPA WebUI (ecpa-web), separado da chave de gerenciamento do núcleo CPA e das chaves de API. Alterá-la invalida outras sessões ativas."
  ),
  webUiPasswordChange: text('修改密码', 'Change password', 'パスワードを変更', "Alterar senha"),
  coreManagementKeySubtitle: text(
    '用于登录 CPA 内置后台与调用管理接口，独立于 API 鉴权密钥',
    'Used for the CPA built-in console and kernel Management API, separate from API keys',
    'CPA 内蔵管理画面とコア管理 API 用。API 認証キーとは別用途です',
    "Usada no console interno do CPA e na API de gerenciamento, separada das chaves de API"
  ),
  coreManagementKeyConfigured: text('已配置', 'Configured', '設定済み', "Configurada"),
  coreManagementKeyUnset: text('未配置', 'Not set', '未設定', "Não definida"),
  coreManagementKeyChange: text('修改密钥', 'Change key', 'キーを変更', "Alterar chave"),
  nativeRouting: text('凭据选择与会话', 'Credential selection & sessions', '認証情報の選択とセッション', "Seleção de credenciais e sessões"),
  nativeRetry: text('重试与冷却', 'Retries & cooldowns', '再試行とクールダウン', "Novas tentativas e períodos de espera"),
  reverseProxyTitle: text('对外访问', 'External access', '外部アクセス', "Acesso externo"),
  reverseProxyIntro: text(
    '让外部设备通过 HTTPS 访问本机内核：请求先到这里的端口，再转发给只监听本机的内核。',
    'Allow external devices to reach this machine over HTTPS: requests land on this port and are forwarded to the core, which only listens on this machine.',
    '外部デバイスから HTTPS 経由でローカルコアにアクセスできるようにします。リクエストはこのポートに届き、ローカルでのみ待ち受けるコアに転送されます。', "Permita que dispositivos externos acessem esta máquina por HTTPS. As requisições chegam a esta porta e são encaminhadas ao núcleo, que só escuta nesta máquina."
  ),
  reverseProxyEnable: text('启用反向代理', 'Enable reverse proxy', 'リバースプロキシを有効にする', "Ativar proxy reverso"),
  reverseProxyEnableHint: text(
    '开启后自动把内核绑定到 127.0.0.1 并设置 trusted-proxies，管理接口仍然只允许本机访问。',
    'When enabled, automatically binds the core to 127.0.0.1 and configures trusted-proxies, keeping the management API local-only.',
    '有効にすると自動的にコアを 127.0.0.1 にバインドして trusted-proxies を設定し、管理インターフェースは引き続きローカルからのみアクセスを許可します。', "Quando ativado, configura o núcleo para escutar em 127.0.0.1 e define trusted-proxies automaticamente, mantendo a API de gerenciamento acessível apenas localmente."
  ),
  reverseProxyRouteTitle: text('访问路径', 'Access route', 'アクセス経路', "Rota de acesso"),
  reverseProxyRoutePublic: text('对外地址', 'Public address', '公開アドレス', "Endereço público"),
  reverseProxyRouteLocal: text('本机内核', 'Local core', 'ローカルコア', "Núcleo local"),
  reverseProxyCertTitle: text('HTTPS 证书', 'HTTPS certificate', 'HTTPS 証明書', "Certificado HTTPS"),
  reverseProxyCertIntro: text(
    '证书与私钥用于提供 HTTPS。自签名证书仅适合内网测试。',
    'Certificate and private key are required for HTTPS. Self-signed certificates are only suitable for local network testing.',
    'HTTPS を提供するには証明書と秘密鍵が必要です。自己署名証明書はローカルネットワークでのテストにのみ適しています。', "HTTPS exige certificado e chave privada. Certificados autoassinados são adequados apenas para testes na rede local."
  ),
  reverseProxyAdvancedTitle: text('高级设置', 'Advanced settings', '高度な設定', "Configurações avançadas"),
  reverseProxyAdvancedHint: text('通常保持默认即可。', 'Usually keeping default values is recommended.', '通常はデフォルトのままで問題ありません。', "Em geral, recomenda-se manter os valores padrão."),
  reverseProxyBindHint: text('默认 0.0.0.0（监听所有网卡），也可指定本机局域网 IP 或 127.0.0.1', 'Defaults to 0.0.0.0 (all interfaces); can also be set to a specific LAN IP or 127.0.0.1', 'デフォルトは 0.0.0.0（全インターフェース）。特定の LAN IP や 127.0.0.1 も指定可能', "O padrão é 0.0.0.0 (todas as interfaces). Também aceita um IP específico da rede local ou 127.0.0.1"),
  reverseProxyListenEndpoint: text('监听地址与端口', 'Listen IP & port', 'リッスン IP・ポート', "IP e porta de escuta"),
  reverseProxyForwardTo: text('转发至', 'Forwards to', '転送先', "Encaminha para"),
  reverseProxyTargetEndpoint: text('转发目标（本机内核）', 'Forward target (local core)', '転送先（ローカルコア）', "Destino (núcleo local)"),
  reverseProxyListenHostInvalid: text('请输入有效的监听 IP 或主机地址（不含协议或端口）', 'Enter a valid listen IP or host (without protocol or port)', '有効なリッスン IP またはホストを入力してください（プロトコルやポートを除く）', "Informe um IP ou host de escuta válido (sem protocolo nem porta)"),
  reverseProxyHardeningOk: text(
    '内核保护已就绪：只监听 127.0.0.1，trusted-proxies 已设置。',
    'Core protection is ready: listening only on 127.0.0.1, trusted-proxies configured.',
    'コア保護の準備が完了しました: 127.0.0.1 のみでリッスンし、trusted-proxies が設定されています。', "Proteção do núcleo pronta: escuta apenas em 127.0.0.1 e trusted-proxies está configurado."
  ),
  reverseProxyHardeningPending: text(
    '内核保护将在内核重启后生效。',
    'Core protection will take effect after core restarts.',
    'コア保護はコアの再起動後に有効になります。', "A proteção do núcleo entra em vigor após reiniciar o núcleo."
  ),
  reverseProxyHardeningFailed: text(
    '内核保护尚未生效，请检查内核配置。',
    'Core hardening is not yet active. Please check core configuration.',
    'コア保護がまだ有効になっていません。コアの設定を確認してください。', "A proteção do núcleo ainda não está ativa. Confira a configuração do núcleo."
  ),
  reverseProxyListenHost: text('监听地址', 'Listen host', 'リッスンホスト', "Endereço de escuta"),
  reverseProxyListenHostHint: text('反向代理监听绑定的主机地址，默认 0.0.0.0', 'Host address the reverse proxy listens on, default 0.0.0.0', 'リバースプロキシが待ち受けるホストアドレス（デフォルト: 0.0.0.0）', "Endereço em que o proxy reverso escuta. O padrão é 0.0.0.0."),
  reverseProxyListenPort: text('监听端口', 'Listen port', 'リッスンポート', "Porta de escuta"),
  reverseProxyListenPortHint: text('反向代理对外监听的端口，默认 443', 'Port the reverse proxy listens on, default 443', 'リバースプロキシが待ち受けるポート（デフォルト: 443）', "Porta em que o proxy reverso escuta. O padrão é 443."),
  reverseProxyTargetPort: text('目标端口', 'Target port', 'ターゲットポート', "Porta de destino"),
  reverseProxyTargetPortHint: text('反向代理转发流量的目标端口，默认为核心端口', 'Target port requests are forwarded to, defaults to the core port', 'リクエストの転送先ポート（デフォルトはコアポート）', "Porta que recebe as requisições encaminhadas. A porta do núcleo é o padrão."),
  reverseProxyCertPath: text('证书路径', 'Certificate path', '証明書パス', "Caminho do certificado"),
  reverseProxyCertPathHint: text('PEM 格式的 TLS 证书文件路径', 'Path to the PEM TLS certificate file', 'PEM 形式の TLS 証明書ファイルのパス', "Caminho do arquivo de certificado TLS em PEM"),
  reverseProxyCertPlaceholder: text('/path/to/cert.pem', '/path/to/cert.pem', '/path/to/cert.pem', "/path/to/cert.pem"),
  reverseProxyKeyPath: text('私钥路径', 'Private key path', '秘密鍵パス', "Caminho da chave privada"),
  reverseProxyKeyPathHint: text('PEM 格式的 TLS 私钥文件路径', 'Path to the matching PEM TLS private key file', '対応する PEM 形式の TLS 秘密鍵ファイルのパス', "Caminho do arquivo PEM da chave privada correspondente"),
  reverseProxyKeyPlaceholder: text('/path/to/key.pem', '/path/to/key.pem', '/path/to/key.pem', "/path/to/key.pem"),
  reverseProxySelectCertTitle: text('选择反向代理证书文件', 'Select reverse proxy certificate file', 'リバースプロキシ証明書ファイルを選択', "Selecionar arquivo do certificado do proxy reverso"),
  reverseProxySelectKeyTitle: text('选择反向代理私钥文件', 'Select reverse proxy private key file', 'リバースプロキシ秘密鍵ファイルを選択', "Selecionar arquivo de chave privada do proxy reverso"),
  reverseProxyCertFile: text('反向代理证书', 'Reverse proxy certificate', 'リバースプロキシ証明書', "Certificado do proxy reverso"),
  reverseProxyKeyFile: text('反向代理私钥', 'Reverse proxy private key', 'リバースプロキシ秘密鍵', "Chave privada do proxy reverso"),
  reverseProxyStart: text('启动', 'Start', '起動', "Iniciar"),
  reverseProxyStop: text('停止', 'Stop', '停止', "Parar"),
  reverseProxyRunning: text('运行中', 'Running', '実行中', "Em execução"),
  reverseProxyStopped: text('已停止', 'Stopped', '停止中', "Parado"),
  reverseProxyStatus: text('代理状态', 'Proxy status', 'プロキシ状態', "Status do proxy"),
  reverseProxyStatusRunning: text('运行状态', 'Running state', '実行状態', "Estado de execução"),
  reverseProxyStatusListening: text('监听地址', 'Listening', 'リッスン', "Escutando"),
  reverseProxyStatusTarget: text('目标地址', 'Target', '転送先', "Destino"),
  reverseProxyStatusRequests: text('请求总数', 'Total requests', 'リクエスト総数', "Total de requisições"),
  reverseProxyBackendNotReady: text('反向代理后端服务未就绪。', 'Reverse proxy backend not ready.', 'リバースプロキシのバックエンドが準備できていません。', "O serviço de proxy reverso não está pronto."),
  reverseProxySaved: text('反向代理设置已保存', 'Reverse proxy settings saved', 'リバースプロキシ設定を保存しました', "Configurações do proxy reverso salvas"),
  reverseProxyRoutePreview: text('监听绑定预览（草稿，保存后生效）', 'Listen bind preview (draft, applies after saving)', 'リッスンバインドのプレビュー（ドラフト、保存後に適用）', "Prévia do endereço de escuta (rascunho, aplicado ao salvar)"),
  reverseProxyRouteClientHint: text(
    '外部设备访问时请使用本机的局域网 IP 或域名，加上已保存的监听端口；0.0.0.0 仅表示监听所有网卡，不能作为客户端访问地址。',
    'External clients should use this machine\'s LAN IP or domain name with the saved listen port; 0.0.0.0 only means listening on all interfaces and is not a client address.',
    '外部クライアントは、このマシンの LAN IP またはドメイン名と保存済みのリッスンポートを使用してください。0.0.0.0 はすべてのインターフェースでの待ち受けを意味し、クライアントアドレスではありません。', "Os clientes externos devem usar o IP desta máquina na rede local ou seu domínio, junto à porta de escuta salva. 0.0.0.0 significa apenas que o serviço escuta em todas as interfaces: não é um endereço para conectar clientes."
  ),
  reverseProxyRouteHostPlaceholder: text('本机IP或域名', 'server-ip-or-domain', 'サーバーIPまたはドメイン', "ip-ou-dominio-do-servidor"),
  reverseProxySaveApplyHint: text('切换开关后需点击保存才会生效。', 'Switch changes take effect only after saving.', '切り替えは保存後にのみ有効になります。', "As alterações do controle só entram em vigor após salvar."),
  webUiNetworkHostHint: text(
    '设置 ECPA WebUI（ecpa-web，本网页控制面板）的监听 IP（如 127.0.0.1、0.0.0.0 或局域网 IP），与 CPA 内核（8317）及 CPA 内置管理后台相互独立。保存到 config.toml 的 [webui] 段，重启 ecpa-web 后生效。',
    'Set the listen IP for ECPA WebUI (ecpa-web, this web control panel), separate from the CPA core (8317) and CPA built-in management console. Saved under [webui] in config.toml and applied after restarting ecpa-web.',
    'ECPA WebUI（ecpa-web、本コントロールパネル）の待受 IP を設定します。CPA コア（8317）および CPA 内蔵管理画面とは独立しています。config.toml の [webui] に保存され、ecpa-web の再起動後に反映されます。',
    "Define o IP de escuta do ECPA WebUI (ecpa-web, este painel web), separado do núcleo CPA (8317) e do console interno do CPA. Salvo em [webui] no config.toml e aplicado após reiniciar o ecpa-web."
  ),
  webUiNetworkPortHint: text(
    '设置 ECPA WebUI（ecpa-web）自身的监听端口（默认 9317，范围 1–65535），保存到 config.toml 的 [webui] 段，重启 ecpa-web 后生效。',
    'Set the listen port for ECPA WebUI (ecpa-web, default 9317, range 1–65535). Saved under [webui] in config.toml and applied after restarting ecpa-web.',
    'ECPA WebUI（ecpa-web）の待受ポート（既定 9317、1–65535）を設定します。config.toml の [webui] に保存され、ecpa-web の再起動後に反映されます。',
    "Define a porta de escuta do ECPA WebUI (ecpa-web, padrão 9317, intervalo 1–65535). Salvo em [webui] no config.toml e aplicado após reiniciar o ecpa-web."
  ),
  webUiNetworkRestartHint: text(
    '写入 config.toml [webui]，重启 ecpa-web 后生效',
    'Saved to config.toml [webui]; restart ecpa-web to apply',
    'config.toml [webui] に保存、ecpa-web 再起動後に反映',
    "Salvo em config.toml [webui]; reinicie o ecpa-web para aplicar"
  ),
  webUiNetworkSaved: text(
    'ECPA WebUI 监听配置已写入 config.toml 的 [webui] 段，请重启 ecpa-web 使新地址生效。',
    'ECPA WebUI listen settings saved under [webui] in config.toml. Restart ecpa-web to apply the new address.',
    'ECPA WebUI の待受設定を config.toml の [webui] に保存しました。新しいアドレスを反映するには ecpa-web を再起動してください。',
    "Configurações de escuta do ECPA WebUI salvas em [webui] no config.toml. Reinicie o ecpa-web para aplicar o novo endereço."
  ),
  webUiNetworkSavedActive: text(
    'ECPA WebUI 监听配置已保存。',
    'ECPA WebUI listen settings saved.',
    'ECPA WebUI の待受設定を保存しました。',
    "Configurações de escuta do ECPA WebUI salvas."
  ),
  webUiNetworkRestartPendingShort: text(
    '重启 ecpa-web 后生效',
    'restart ecpa-web to apply',
    'ecpa-web 再起動後に反映',
    'reinicie o ecpa-web para aplicar'
  ),
  webUiNetworkOverrideShort: text(
    '由启动参数/环境变量覆盖',
    'overridden by CLI flag / env',
    '起動引数・環境変数で上書き中',
    'sobrescrito por argumento / env'
  ),
  webUiNetworkRestartPending: text(
    '已保存的 ECPA WebUI 监听地址与当前运行地址不一致，重启 ecpa-web 后生效。',
    'Saved ECPA WebUI listen address differs from the active server binding; restart ecpa-web to apply.',
    '保存済みの ECPA WebUI 待受アドレスが現在の稼働アドレスと異なります。ecpa-web を再起動すると反映されます。',
    "O endereço salvo do ECPA WebUI difere do endereço ativo atual; reinicie o ecpa-web para aplicar."
  ),
  webUiNetworkOverrideNotice: text(
    '当前监听地址或端口由命令行参数（--host / --port）或环境变量（ECPA_WEB_HOST / ECPA_WEB_PORT）覆盖，重启时这些参数仍优先于 config.toml 的 [webui] 配置。',
    'Current host or port is overridden by CLI flags (--host / --port) or environment variables (ECPA_WEB_HOST / ECPA_WEB_PORT), which take precedence over config.toml [webui] on restart.',
    '現在のアドレスまたはポートは CLI 引数（--host / --port）または環境変数（ECPA_WEB_HOST / ECPA_WEB_PORT）で上書きされており、再起動時も config.toml の [webui] より優先されます。',
    "O endereço ou porta atual está sobrescrito por argumentos de linha de comando (--host / --port) ou variáveis de ambiente (ECPA_WEB_HOST / ECPA_WEB_PORT), que têm prioridade sobre [webui] no config.toml ao reiniciar."
  ),
  webUiNetworkActivePrefix: text('当前运行', 'Active', '稼働中', "Ativo"),
  webUiNetworkSavedPrefix: text('已保存', 'Saved', '保存済み', "Salvo"),
  webUiNetworkHostInvalid: text(
    '请输入合法的监听 IP（如 127.0.0.1、0.0.0.0、::1）或 localhost',
    'Enter a valid listen IP (such as 127.0.0.1, 0.0.0.0, ::1) or localhost',
    '有効な待受 IP（127.0.0.1、0.0.0.0、::1 など）または localhost を入力してください',
    "Informe um IP de escuta válido (como 127.0.0.1, 0.0.0.0, ::1) ou localhost"
  ),
  githubTokenTitle: text('全局 GitHub 令牌', 'Global GitHub Token', 'グローバル GitHub トークン', 'Token global do GitHub'),
  githubTokenHelp: text(
    '用于插件商店、面板更新、内核版本列表、模型目录及敏感词云端导入等 GitHub 请求，避免匿名 60 次/小时限流。优先于 GITHUB_TOKEN 环境变量，仅向 api.github.com 发送；留空则使用环境变量或匿名请求。',
    'Used for GitHub API requests across the plugin store, panel updates, kernel version list, model catalog, and cloud sensitive-word imports to avoid the 60/hour anonymous rate limit. Takes precedence over GITHUB_TOKEN and is sent only to api.github.com; leave blank to fall back to the environment variable or anonymous requests.',
    'プラグインストア、パネル更新、コアバージョン一覧、モデルカタログ、機密語のクラウドインポートなどの GitHub API リクエストで使用し、匿名 60 回/時間の制限を回避します。GITHUB_TOKEN 環境変数より優先され、api.github.com にのみ送信されます。',
    'Usado nas requisições à API do GitHub da loja de plugins, atualizações do painel, lista de versões do núcleo, catálogo de modelos e importação de termos sensíveis para evitar o limite anônimo de 60/hora. Tem prioridade sobre GITHUB_TOKEN e só é enviado para api.github.com.'
  ),
  githubTokenCreate: text('创建令牌', 'Create token', 'トークンを作成', 'Criar token'),
  githubTokenCreateHint: text(
    '无需任何权限：在打开的页面中选择有效期，权限（Select scopes）全部保持不勾选，点击底部 Generate token，再将 ghp_ 开头的令牌粘贴到上方。',
    'No permissions needed: on the page that opens, choose an expiration, leave every scope unchecked, click Generate token at the bottom, then paste the ghp_ token above.',
    '権限は不要です。開いたページで有効期限を選び、スコープ（Select scopes）はすべて未選択のまま下部の Generate token をクリックし、ghp_ で始まるトークンを上に貼り付けてください。',
    'Nenhuma permissão é necessária. Na página aberta, escolha uma validade, deixe todos os escopos desmarcados, clique em Generate token no fim da página e cole acima o token que começa com ghp_.'
  ),
  githubTokenShow: text('显示令牌', 'Show token', 'トークンを表示', 'Mostrar token'),
  githubTokenHide: text('隐藏令牌', 'Hide token', 'トークンを隠す', 'Ocultar token'),
  githubTokenSaved: text('GitHub 令牌已保存', 'GitHub token saved', 'GitHub トークンを保存しました', 'Token do GitHub salvo'),
} satisfies Record<string, TemplateText>;

const isReverseProxyPort = (value: number): boolean =>
  Number.isInteger(value) && value >= 1 && value <= 65535;

export const resolveReverseProxySaveConfig = (
  draft: ReverseProxyConfig,
  saved?: ReverseProxyConfig | null,
  running?: boolean,
): ReverseProxyConfig => {
  if (draft.enabled) return draft;
  const wasActive = saved?.enabled === true || running === true;
  const portsValid = isReverseProxyPort(draft.listenPort) && isReverseProxyPort(draft.targetPort);
  return !portsValid && wasActive && saved ? { ...draft, ...saved, enabled: false } : draft;
};

let requestedSettingPath: string | null = null;
export const openSettingField = (path: readonly string[]) => {
  requestedSettingPath = path.join('.');
  window.dispatchEvent(new CustomEvent('app:navigate', { detail: 'config' }));
};
export const takeRequestedSettingField = () => {
  const path = requestedSettingPath;
  requestedSettingPath = null;
  if (path === 'server.github-token') {
    return { category: 'general' as const, target: 'config-github-token', field: 'config-input-github-token' };
  }
  if (path === 'management.secret-key' || path === 'remote-management.secret-key') {
    return { category: 'general' as const, target: 'config-native-management' };
  }
  for (const category of settingsCategories) for (const group of settingsTemplateGroups[category.id]) {
    const index = group.fields.findIndex(field => field.path.join('.') === path);
    if (index >= 0) return { category: category.id, target: `config-group-${group.id}`, field: `template-field-${group.id}-${index}` };
  }
  return null;
};
