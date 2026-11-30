import type { TemplateConfigField, TemplateConfigGroup } from './templateConfig';

const text = (zh: string, en: string, ja: string, ptBR?: string) => ({ zh, en, ja, ptBR });
// PT-BR field labels are optional: fields without an entry fall back to English.
const ptBRFieldLabels: Partial<Record<string, string>> = {
  "management.allow-remote": "Permitir gerenciamento remoto",
  "management.disable-control-panel": "Desativar painel de controle integrado",
  "management.disable-auto-update-panel": "Desativar atualizações automáticas do painel",
  "management.panel-github-repository": "Repositório do painel no GitHub",
  "server.github-token": "Token de acesso do GitHub",
  "management.base-url": "URL base de gerenciamento do TUI",
  "server.max-request-body-bytes": "Tamanho máximo do corpo da requisição (bytes)",
  "server.response-compression.enabled": "Ativar compactação de respostas",
  "server.response-compression.min-bytes": "Tamanho mínimo para compactação (bytes)",
  "server.discovery.enabled": "Ativar descoberta de serviços por mDNS",
  "server.trusted-proxies": "Proxies confiáveis",
  "observability.logs.request-log": "Registrar requisições e respostas",
  "observability.pprof.enable": "Ativar servidor pprof",
  "observability.pprof.addr": "Endereço de escuta do pprof",
  "routing.session-affinity-subagents": "Vincular subagentes às credenciais da sessão principal",
  "routing.session-affinity-rebind-on": "Gatilho para revincular a sessão",
  "routing.retry.request-retry": "Rodadas de novas tentativas da requisição",
  "routing.retry.max-retry-credentials": "Máximo de credenciais por rodada",
  "routing.retry.max-retry-interval": "Espera máxima entre tentativas (segundos)",
  "routing.force-model-prefix": "Exigir correspondência do prefixo do modelo",
  "routing.cooldown.save-cooldown-status": "Manter estado de espera",
  "routing.cooldown.transient-error-cooldown-seconds": "Espera após erro temporário (segundos)",
  "requests.passthrough-headers": "Repassar cabeçalhos da resposta do provedor",
  "requests.nonstream-keepalive-interval": "Intervalo para manter a conexão sem streaming (segundos)",
  "requests.streaming.keepalive-seconds": "Intervalo para manter a conexão com streaming (segundos)",
  "requests.tls-handshake-timeout-seconds": "Tempo limite da negociação TLS com o provedor (segundos)",
  "requests.streaming.send-keepalive-before-ft": "Manter a conexão antes do primeiro token",
  "requests.streaming.bootstrap-retries": "Tentativas de início antes do primeiro byte",
  "client.codex.enable-apply-patch": "Anunciar suporte a apply_patch",
  "client.codex.optimize-multi-agent-v2": "Ativar otimização multiagente v2",
  "client.codex.web-search-result-cache.enabled": "Ativar cache de pesquisa na web do Codex",
  "client.codex.web-search-result-cache.ttl": "Validade do cache de pesquisa",
  "client.codex.web-search-result-cache.limit": "Limite do cache de pesquisa",
  "multimedia.disable-image-generation": "Política de geração de imagens",
  "multimedia.gpt-image-2-base-model": "Modelo base do GPT Image 2",
  "multimedia.video-result-auth-cache-ttl": "Validade do cache de autenticação de resultados de vídeo",
};
const field = (path: string, type: TemplateConfigField['type'], zh: string, en: string, ja: string, defaultValue: unknown, description?: ReturnType<typeof text>, extra: Partial<TemplateConfigField> = {}): TemplateConfigField => ({
  path: path.split('.'),
  type,
  label: text(zh, en, ja, ptBRFieldLabels[path]),
  defaultValue: path === 'client.codex.enable-apply-patch' || path === 'client.codex.optimize-multi-agent-v2' ? true : defaultValue,
  description,
  ...extra,
});

export const generalTemplateGroups: readonly TemplateConfigGroup[] = [
  {
    id: 'management', title: text('管理接口与面板', 'Management API & panel', '管理 API とパネル', "API e painel de gerenciamento"),
    fields: [
      field('management.allow-remote', 'boolean', '允许远程管理', 'Allow remote management', 'リモート管理を許可', false, text('允许非本机访问管理接口，仍需内核管理密钥。', 'Allow non-local management requests; a core management key is still required.', '他の端末からの管理 API アクセスを許可します。コア管理キーは引き続き必要です。', "Permite requisições de gerenciamento externas. A chave de gerenciamento do núcleo continua obrigatória.")),
      field('management.disable-control-panel', 'boolean', '禁用内置管理面板', 'Disable bundled control panel', '内蔵管理パネルを無効化', false),
      field('management.disable-auto-update-panel', 'boolean', '禁用面板自动更新', 'Disable automatic panel updates', 'パネルの自動更新を無効化', false, text('缺少面板时仍会在首次访问时下载。', 'A missing panel is still downloaded on first access.', 'パネルが存在しない場合は、初回アクセス時にダウンロードします。', "Se o painel não estiver disponível, ele será baixado no primeiro acesso.")),
      field('management.panel-github-repository', 'string', '管理面板仓库', 'Panel GitHub repository', '管理パネルの GitHub リポジトリ', 'https://github.com/router-for-me/Cli-Proxy-API-Management-Center', text('支持 GitHub 仓库 URL 或 releases API URL。', 'Accepts a GitHub repository URL or releases API URL.', 'GitHub リポジトリ URL または releases API URL を指定できます。', "Aceita a URL de um repositório do GitHub ou da API de releases.")),
      field('server.github-token', 'string', 'GitHub 访问令牌', 'GitHub access token', 'GitHub アクセストークン', '', text('插件商店、面板更新和敏感词云端导入查询 GitHub 时使用，避免匿名请求被限流（每小时 60 次）。令牌只发送给 api.github.com；留空时使用 GITHUB_TOKEN 环境变量。', 'Used by the plugin store, panel updates and cloud sensitive-word imports when querying GitHub, avoiding the anonymous rate limit of 60 requests per hour. The token is only sent to api.github.com; leave blank to use the GITHUB_TOKEN environment variable.', 'プラグインストア、パネル更新、機密語のクラウドインポートが GitHub に問い合わせる際に使用し、匿名リクエストの制限（1 時間 60 回）を回避します。トークンは api.github.com にのみ送信されます。空欄では GITHUB_TOKEN 環境変数を使用します。', "Usado pela loja de plugins, pelas atualizações do painel e pela importação de termos sensíveis ao consultar o GitHub. Evita o limite anônimo de 60 requisições por hora. O token só é enviado a api.github.com; deixe em branco para usar a variável de ambiente GITHUB_TOKEN."), { sensitive: true, placeholder: 'ghp_…', link: { url: 'https://github.com/settings/tokens/new?description=EasyCLIProxyAPI', label: text('创建令牌', 'Create token', 'トークンを作成', "Criar token"), hint: text('无需任何权限：在打开的页面中选择有效期，权限（Select scopes）全部保持不勾选，点击底部 Generate token，再将 ghp_ 开头的令牌粘贴到上方。', 'No permissions needed: on the page that opens, choose an expiration, leave every scope unchecked, click Generate token at the bottom, then paste the ghp_ token above.', '権限は不要です。開いたページで有効期限を選び、スコープ（Select scopes）はすべて未選択のまま下部の Generate token をクリックし、ghp_ で始まるトークンを上に貼り付けてください。', "Nenhuma permissão é necessária. Na página aberta, escolha uma validade, deixe todos os escopos desmarcados, clique em Generate token no fim da página e cole acima o token que começa com ghp_.") } }),
      field('management.base-url', 'string', 'TUI 管理接口地址', 'TUI management base URL', 'TUI 管理 API のベース URL', '', text('仅用于内核 TUI 客户端模式，不更改桌面应用的连接地址。留空使用本机端口。', 'Used only by the core TUI client. Does not change the desktop connection. Leave blank to use the local port.', 'コアの TUI クライアントモード専用です。デスクトップアプリの接続先は変わりません。空欄ではローカルポートを使用します。', "Usada apenas pelo cliente TUI do núcleo. Não altera a conexão do aplicativo. Deixe em branco para usar a porta local.")),
    ],
  },
  {
    id: 'server', title: text('服务与网络', 'Server & network', 'サーバーとネットワーク', "Servidor e rede"),
    fields: [
      field('server.max-request-body-bytes', 'number', '最大请求体限制 (字节)', 'Max request body size (bytes)', '最大リクエスト本文サイズ (バイト)', 0, text('限制客户端入站请求体的最大大小（0 表示使用默认或不限制）。', 'Limit the maximum size of incoming client request bodies (0 for default or unlimited).', '受信クライアントリクエスト本文の最大サイズを制限します（0 でデフォルトまたは無制限）。', "Limita o tamanho do corpo das requisições recebidas dos clientes (0 usa o padrão ou não impõe limite)."), { min: 0 }),
      field('server.response-compression.enabled', 'boolean', '启用下行响应压缩', 'Enable response compression', 'レスポンス圧縮を有効化', false, text('启用后对大于阈值的响应使用 gzip 压缩。', 'Compress responses larger than the threshold using gzip.', '有効にすると閾値を超えるレスポンスを gzip 圧縮します。', "Compacta com gzip as respostas acima do limite.")),
      field('server.response-compression.min-bytes', 'number', '压缩最小阈值 (字节)', 'Compression minimum bytes', '圧縮の最小サイズ (バイト)', 1024, text('触发下行响应压缩的最小字节数阈值。', 'Minimum response size in bytes before compression is applied.', 'レスポンス圧縮を適用する最小サイズ（バイト）の閾値。', "Tamanho mínimo em bytes que ativa a compactação da resposta."), { min: 0 }),
      field('server.discovery.enabled', 'boolean', '启用局域网 mDNS 服务发现', 'Enable mDNS service discovery', 'mDNS サービス検出を有効化', false, text('通过 mDNS 在局域网中广播服务，修改后重启内核生效。', 'Broadcast the service over mDNS on the local network. Core restarts after saving.', 'ローカルネットワーク上で mDNS によりサービスを検出可能にします。保存後にコアを再起動します。', "Anuncia o serviço por mDNS na rede local. O núcleo reinicia após salvar."), { restart: true }),
      field('server.trusted-proxies', 'string-list', '受信任的代理地址', 'Trusted proxies', '信頼するプロキシ', [], text('每行一个 IP 或 CIDR；仅信任来自这些地址的转发头。', 'One IP or CIDR per line. Forwarded headers are trusted only from these addresses.', '1 行に 1 つの IP または CIDR。これらのアドレスからの転送ヘッダーのみ信頼します。', "Um IP ou CIDR por linha. Cabeçalhos encaminhados só são aceitos desses endereços.")),
    ],
  },
  {
    id: 'diagnostics', title: text('请求日志与诊断', 'Request logging & diagnostics', 'リクエストログと診断', "Logs de requisições e diagnóstico"),
    description: text('应用日志、请求报文日志和用量统计独立配置。', 'Application logs, request/response logs and usage aggregation are configured separately.', 'アプリログ、リクエストと応答のログ、使用量集計は個別に設定します。', "Configure separadamente os logs do aplicativo, os logs de requisições e respostas e a agregação de uso."),
    fields: [
      field('observability.logs.request-log', 'boolean', '记录请求与响应', 'Log requests and responses', 'リクエストと応答を記録', false, text('请求日志可能包含请求与响应内容。', 'Request logs may include request and response content.', 'ログにはリクエストや応答の内容が含まれる場合があります。', "Os logs de requisições podem conter o conteúdo das requisições e respostas.")),
      field('observability.pprof.enable', 'boolean', '启用性能诊断服务', 'Enable pprof server', 'pprof サーバーを有効化', false),
      field('observability.pprof.addr', 'string', '性能诊断监听地址', 'pprof listen address', 'pprof の待ち受けアドレス', '127.0.0.1:8316'),
    ],
  },
];

export const routingTemplateGroups: readonly TemplateConfigGroup[] = [
  {
    id: 'routing-advanced', title: text('会话与冷却策略', 'Session & cooldown behavior', 'セッションとクールダウンの動作', "Sessões e períodos de espera"),
    fields: [
      field('routing.session-affinity-subagents', 'boolean', '子代理继承父会话凭据', 'Bind subagents to parent credentials', '子エージェントで親セッションの認証情報を使用', true, text('仅在启用会话粘性时生效。关闭后子代理按回退选择器分配。', 'Effective only with session affinity. When disabled, subagents use the fallback selector.', 'セッション固定が有効な場合のみ適用します。無効にすると子エージェントは代替選択方式を使用します。', "Só tem efeito com afinidade de sessão. Quando desativado, os subagentes usam o seletor alternativo.")),
      field('routing.session-affinity-rebind-on', 'select', '会话重绑触发条件', 'Session rebind trigger', 'セッション再バインドのトリガー', 'quota', text('粘性会话与已绑定凭据解绑并重新分配的触发条件。选择“从不重绑”时，已建立的会话绑定始终留在原凭据，不会移到其他凭据。', 'Conditions under which sticky sessions unbind and reassign to a new credential. With "Never rebind", an established session binding always stays on its original credential and is never moved to another one.', 'セッション固定がバインドされた認証情報を解放して再割り当てする条件。「再バインドしない」を選ぶと、確立済みのセッションのバインドは元の認証情報のままで、他の認証情報へ移動しません。', "Condições em que sessões vinculadas deixam uma credencial e são associadas a outra. Com “Nunca revincular”, as sessões já vinculadas mantêm sempre a credencial original."), {
        options: [
          { value: 'quota', label: text('仅配额耗尽（默认）', 'Quota exhaustion only (default)', 'クォータ枯渇時のみ（既定）', "Somente ao esgotar a cota (padrão)") },
          { value: 'any', label: text('任意错误', 'Any error', '任意のエラー', "Qualquer erro") },
          { value: 'never', label: text('从不重绑', 'Never rebind', '再バインドしない', "Nunca revincular") },
        ],
      }),
      field('routing.retry.request-retry', 'number', '单请求重试轮数', 'Request retry rounds', 'リクエストの再試行ラウンド数', 0, text('单个请求最多执行的重试轮数，0 沿用默认。', 'Maximum retry rounds for a single request (0 uses default).', '1 リクエストあたりの最大再試行ラウンド数（0 で既定値）。', "Máximo de rodadas de novas tentativas por requisição (0 usa o padrão)."), { min: 0 }),
      field('routing.retry.max-retry-credentials', 'number', '单轮最大尝试凭据数', 'Max credentials per retry round', '再試行ごとの最大認証情報数', 0, text('单次失败重试轮次中最多尝试更换的凭据数量，0 沿用默认。', 'Maximum number of credentials to attempt during a retry round (0 uses default).', '1 回の再試行ラウンドで切り替える認証情報の最大数（0 で既定値）。', "Máximo de credenciais testadas em uma rodada de novas tentativas (0 usa o padrão)."), { min: 0 }),
      field('routing.retry.max-retry-interval', 'number', '凭据冷却等待上限 (秒)', 'Max cooldown wait (seconds)', 'クールダウン待ちの上限 (秒)', 0, text('等待凭据冷却恢复的最大等待时间（秒），0 沿用默认。', 'Maximum wait time in seconds for credentials to exit cooldown (0 uses default).', '認証情報のクールダウン解除を待機する最大秒数（0 で既定値）。', "Tempo máximo de espera, em segundos, para as credenciais ficarem disponíveis novamente (0 usa o padrão)."), { min: 0 }),
      field('routing.force-model-prefix', 'boolean', '强制模型前缀匹配', 'Enforce model prefix matching', 'モデル接頭辞の一致を必須にする', false, text('无前缀模型请求只使用无前缀凭据，前缀等于模型名的情况除外。', 'Unprefixed requests only use credentials without a prefix, except when prefix equals model name.', '接頭辞のないモデル要求には接頭辞のない認証情報のみを使用します。接頭辞とモデル名が一致する場合を除きます。', "Requisições sem prefixo usam apenas credenciais sem prefixo, exceto quando o prefixo é igual ao nome do modelo.")),
      field('routing.cooldown.save-cooldown-status', 'boolean', '持久保存冷却状态', 'Persist cooldown status', 'クールダウン状態を永続化', false, text('将凭据冷却状态保存到认证文件旁的 .cds 文件。', 'Save per-credential cooldown state in .cds files next to auth files.', '認証情報ごとのクールダウン状態を認証ファイルと同じ場所の .cds ファイルに保存します。', "Salva o estado de espera de cada credencial em arquivos .cds junto aos arquivos de autenticação.")),
      field('routing.cooldown.transient-error-cooldown-seconds', 'number', '瞬时错误冷却秒数', 'Transient error cooldown (seconds)', '一時的なエラーのクールダウン秒数', 0, text('0 沿用 60 秒；-1 禁用瞬时错误冷却。', 'Zero uses the legacy 60 seconds; -1 disables transient error cooldown.', '0 は従来の 60 秒を使用し、-1 は一時的なエラーのクールダウンを無効化します。', "Zero usa o padrão anterior de 60 segundos; -1 desativa a espera após erros temporários."), { min: -1, max: 2147483647 }),
    ],
  },
];

export const requestTemplateGroups: readonly TemplateConfigGroup[] = [
  {
    id: 'request-behavior', title: text('请求与连接保持', 'Requests & keep-alives', 'リクエストと接続維持', "Requisições e manutenção de conexão"), fields: [
      field('requests.passthrough-headers', 'boolean', '透传上游响应头', 'Pass through upstream response headers', '上流の応答ヘッダーを転送', false, text('转发经过过滤的上游响应头。', 'Forward filtered upstream response headers.', 'フィルター済みの上流応答ヘッダーを転送します。', "Repassa os cabeçalhos filtrados da resposta do provedor.")),
      field('requests.nonstream-keepalive-interval', 'number', '非流式保活间隔（秒）', 'Non-streaming keep-alive interval (seconds)', '非ストリーミングの接続維持間隔（秒）', 0, text('大于 0 时定期发送空行，减少空闲超时。', 'When positive, periodically emit blank lines to prevent idle timeouts.', '正の値では定期的に空行を送信し、アイドルタイムアウトを防ぎます。', "Se positivo, envia linhas em branco periodicamente para evitar tempos limite por inatividade."), { min: -2147483648, max: 2147483647 }),
      field('requests.streaming.keepalive-seconds', 'number', '流式保活间隔（秒）', 'Streaming keep-alive interval (seconds)', 'ストリーミングの接続維持間隔（秒）', 0, text('0 或负数禁用。', 'Zero or negative disables keep-alives.', '0 または負の値で接続維持を無効化します。', "Zero ou valor negativo desativa a manutenção da conexão."), { min: -2147483648, max: 2147483647 }),
      field('requests.tls-handshake-timeout-seconds', 'number', '上游 TLS 握手超时 (秒)', 'Upstream TLS handshake timeout (seconds)', '上流 TLS ハンドシェイクのタイムアウト (秒)', 0, text('向上游建立 TLS 握手连接的超时时间（秒），0 沿用默认。', 'Timeout in seconds when establishing an upstream TLS handshake (0 uses default).', '上流との TLS ハンドシェイク接続タイムアウト（秒）。0 で既定値を使用します。', "Tempo limite em segundos para negociar TLS com o provedor (0 usa o padrão)."), { min: 0 }),
      field('requests.streaming.send-keepalive-before-ft', 'boolean', '首个 Token 前发送保活心跳', 'Send keepalive before first token', '最初のトークン前に接続維持を送信', false, text('在收到首个有效内容 Token 前定期发送 SSE 保活注释行。', 'Emit SSE keepalive comment lines before receiving the first token.', '最初のトークンを受信する前に SSE 接続維持コメント行を定期送信します。', "Envia linhas de comentário SSE para manter a conexão até receber o primeiro token.")),
      field('requests.streaming.bootstrap-retries', 'number', '首字节前启动重试次数', 'Bootstrap retries before first byte', '最初のバイト前の起動再試行回数', 0, text('流式请求在接收到首个字节前遇到瞬时错误时的启动重试次数。', 'Number of bootstrap retries on transient errors before receiving the first stream byte.', 'ストリームの最初のバイトを受信する前に一時エラーが発生した際の起動再試行回数。', "Número de novas tentativas de início após erros temporários, antes de receber o primeiro byte do fluxo."), { min: 0 }),
    ],
  },
  {
    id: 'codex-client', title: text('Codex 客户端兼容', 'Codex client compatibility', 'Codex クライアントの互換性', "Compatibilidade com o cliente Codex"), fields: [
      field('client.codex.enable-apply-patch', 'boolean', '公开 apply_patch 工具能力', 'Advertise apply_patch support', 'apply_patch の対応状況を公開', false, text('在客户端模型目录中，将所有路由执行器均支持的模型标记为支持 freeform；关闭时清空 apply_patch_tool_type。', 'Advertise freeform in client model catalogs only for models supported by every routing executor. When disabled, clear apply_patch_tool_type.', 'すべてのルーティング実行器が対応するモデルのみ、クライアントのモデル一覧で freeform 対応を公開します。無効にすると apply_patch_tool_type を空にします。', "Anuncia freeform nos catálogos de modelos do cliente apenas para os modelos aceitos por todos os executores de roteamento. Quando desativado, limpa apply_patch_tool_type.")),
      field('client.codex.optimize-multi-agent-v2', 'boolean', '启用多代理优化 v2', 'Enable multi-agent optimization v2', 'マルチエージェント最適化 v2 を有効化', false, text('刷新 spawn_agent 模型说明、去除消息参数加密并规范化代理消息；同时适用于 OAuth 和 API 密钥请求。', 'Refresh spawn_agent model descriptions, remove message parameter encryption and normalize agent messages for both OAuth and API-key requests.', 'spawn_agent のモデル説明を更新し、メッセージパラメーターの暗号化を解除して、エージェントのメッセージを正規化します。OAuth と API キーの両方の要求に適用します。', "Atualiza as descrições dos modelos em spawn_agent, remove a criptografia dos parâmetros das mensagens e normaliza as mensagens de agentes em requisições com OAuth ou chave de API.")),
      field('client.codex.web-search-result-cache.enabled', 'boolean', '启用 Codex 联网搜索缓存', 'Enable Codex web search cache', 'Codex Web 検索キャッシュを有効化', false, text('缓存 Codex 客户端发起的联网搜索结果，减少重复搜索。', 'Cache web search results from Codex clients to avoid redundant searches.', 'Codex クライアントによる Web 検索結果をキャッシュし、重複検索を減らします。', "Armazena em cache os resultados das pesquisas na web iniciadas por clientes Codex para evitar pesquisas repetidas.")),
      field('client.codex.web-search-result-cache.ttl', 'string', '搜索缓存有效期', 'Search cache TTL', '検索キャッシュの有効期間', '24h', text('使用内核时长格式，例如 1h 或 24h。', 'Use a core duration such as 1h or 24h.', '1h や 24h など、コアの時間表記を使用してください。', "Use uma duração no formato do núcleo, como 1h ou 24h."), {
        validate: (value) => value == null || typeof value === 'string' && (!value.trim() || /^(?:\d+(?:\.\d+)?(?:ns|us|µs|μs|ms|s|m|h))+$/i.test(value.trim()) || /^\d+$/.test(value.trim())) ? null : text('请输入有效时长，例如 30m 或 24h。', 'Enter a valid duration such as 30m or 24h.', '30m や 24h などの有効な時間を入力してください。', "Insira uma duração válida, como 30m ou 24h."),
      }),
      field('client.codex.web-search-result-cache.limit', 'number', '搜索缓存条数上限', 'Search cache limit', '検索キャッシュの最大件数', 0, text('最大缓存搜索条目数量，0 沿用默认。', 'Maximum number of search results to cache (0 uses default).', 'キャッシュする検索結果の最大件数（0 で既定値）。', "Máximo de resultados de pesquisa mantidos no cache (0 usa o padrão)."), { min: 0 }),
    ],
  },
  {
    id: 'multimedia', title: text('图像与视频', 'Images & video', '画像と動画', "Imagens e vídeos"), fields: [
      field('multimedia.disable-image-generation', 'select', '图像生成策略', 'Image generation policy', '画像生成の動作', false, undefined, { options: [
        { value: false, label: text('启用（默认）', 'Enabled (default)', '有効（既定）', "Ativado (padrão)") },
        { value: true, label: text('禁用图像生成', 'Disable image generation', '画像生成を無効化', "Desativar geração de imagens") },
        { value: 'chat', label: text('仅保留图像接口', 'Image endpoints only', '画像 API のみ有効', "Somente endpoints de imagem") },
        { value: 'passthrough', label: text('透传模式', 'Passthrough mode', 'そのまま転送', "Modo de repasse direto") },
      ] }),
      field('multimedia.gpt-image-2-base-model', 'string', 'GPT Image 2 基础模型', 'GPT Image 2 base model', 'GPT Image 2 の基本モデル', 'gpt-5.4-mini', text('留空使用 gpt-5.4-mini；自定义模型名称以 gpt- 开头。', 'Leave blank to use gpt-5.4-mini. Custom model names start with gpt-.', '空欄では gpt-5.4-mini を使用します。カスタムモデル名は gpt- で始まります。', "Deixe em branco para usar gpt-5.4-mini. Nomes de modelos personalizados começam com gpt-."), { validate: (value) => typeof value === 'string' && (!value || value.toLowerCase().startsWith('gpt-')) ? null : text('模型名称必须以 gpt- 开头，或留空使用默认值。', 'Model name must start with gpt-, or leave blank for the default.', 'gpt- で始まるモデル名を入力するか、空欄で既定値を使用してください。', "O nome do modelo deve começar com gpt-. Deixe em branco para usar o padrão.") }),
      field('multimedia.video-result-auth-cache-ttl', 'string', '视频结果认证缓存时长', 'Video result auth cache TTL', '動画結果の認証キャッシュ有効期間', '3h', text('使用内核时长格式，例如 30m 或 3h。', 'Use a core duration such as 30m or 3h.', '30m や 3h など、コアの時間表記を使用してください。', "Use uma duração no formato do núcleo, como 30m ou 3h.")),
    ],
  },
];
