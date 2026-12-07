export type VisualSectionId = 'connectivity' | 'network' | 'logging' | 'streaming' | 'advanced' | 'payload';

export interface ConfigFieldSearchEntry {
  fieldId: string;
  sectionId: VisualSectionId;
  labelKey: string;
  qualifierKey?: string;
  hintKey?: string;
  yamlKeys?: string[];
  keywords?: string[];
}

export const configFieldDomId = (fieldId: string) => `cfg-field-${fieldId}`;

type Translate = (key: string) => string;
const L = (key: string) => (key.includes('sensitive_replacements.') ? key : `config_management.visual.${key}`);

type EntryOpts = { hint?: string; qualifier?: string; keywords?: string[] };
const E = (
  sectionId: VisualSectionId,
  fieldId: string,
  label: string,
  yamlPath: string,
  opts?: EntryOpts,
): ConfigFieldSearchEntry => ({
  fieldId,
  sectionId,
  labelKey: L(label),
  ...(opts?.qualifier ? { qualifierKey: L(opts.qualifier) } : {}),
  ...(opts?.hint ? { hintKey: L(opts.hint) } : {}),
  yamlKeys: yamlPath.split('.'),
  ...(opts?.keywords ? { keywords: opts.keywords } : {}),
});

const A = (sectionId: VisualSectionId, fieldId: string, yamlPath: string, keywords?: string[]) =>
  E(sectionId, fieldId, `additions.${fieldId}.label`, yamlPath, {
    hint: `additions.${fieldId}.hint`,
    ...(keywords ? { keywords } : {}),
  });

const S = (fieldId: string, yamlPath: string, hasHint = true) =>
  E('connectivity', fieldId, `serverExtras.${fieldId}.label`, yamlPath, hasHint ? { hint: `serverExtras.${fieldId}.hint` } : undefined);

export const CONFIG_FIELD_SEARCH_INDEX: ConfigFieldSearchEntry[] = [
  A('network', 'routingSessionAffinitySubagents', 'routing.session-affinity-subagents'),
  A('network', 'saveCooldownStatus', 'routing.cooldown.save-cooldown-status'),
  A('network', 'transientErrorCooldownSeconds', 'routing.cooldown.transient-error-cooldown-seconds'),
  A('network', 'videoResultAuthCacheTTL', 'multimedia.video-result-auth-cache-ttl'),
  A('advanced', 'claudeHeaderTimezone', 'upstream.claude.header-defaults.timezone'),
  A('advanced', 'claudeModelLevelCooling', 'upstream.claude.model-level-cooling'),
  A('advanced', 'claudeDisableCloakMode', 'upstream.claude.disable-claude-cloak-mode'),
  A('advanced', 'claudeCodeDisableCloakingModelList', 'upstream.claude.disable-cloaking-model-list'),
  A('advanced', 'codexDisableCloaking', 'upstream.codex.disable-codex-cloaking'),
  A('advanced', 'codexModelLevelCooling', 'upstream.codex.model-level-cooling'),
  A('advanced', 'codexStreamBootstrapBuffering', 'upstream.codex.stream-bootstrap-buffering'),
  A('advanced', 'codexStreamBootstrapTimeout', 'upstream.codex.stream-bootstrap-timeout'),
  A('advanced', 'codexOptimizeMultiAgentV2', 'client.codex.optimize-multi-agent-v2'),
  A('advanced', 'codexOrphanDelegationCompatibility', 'upstream.codex.orphan-delegation-compatibility'),
  A('advanced', 'codexResponseSteering', 'upstream.codex.response-steering'),
  A('advanced', 'antigravityConnectionPoolEnabled', 'oauth.providers.antigravity.connection-pool.enabled'),
  A('advanced', 'antigravityConnectionPoolIdleTimeout', 'oauth.providers.antigravity.connection-pool.idle-conn-timeout'),
  A('advanced', 'antigravityConnectionPoolMaxIdleConnsPerHost', 'oauth.providers.antigravity.connection-pool.max-idle-conns-per-host'),
  A('advanced', 'xaiInjectXSearch', 'upstream.xai.inject-x-search'),
  A('advanced', 'codexLiveMediaRelayEnabled', 'oauth.providers.codex.live-media-relay.enabled'),
  A('advanced', 'codexLiveMediaRelayMaxSessions', 'oauth.providers.codex.live-media-relay.max-sessions'),
  A('advanced', 'codexLiveMediaRelayDisablePrivateRemoteIPs', 'oauth.providers.codex.live-media-relay.disable-private-remote-ips'),
  A('advanced', 'codexLiveMediaRelayPublicIP', 'oauth.providers.codex.live-media-relay.public-ip'),
  A('advanced', 'codexLiveMediaRelayUDPPortMin', 'oauth.providers.codex.live-media-relay.udp-port-min'),
  A('advanced', 'codexLiveMediaRelayUDPPortMax', 'oauth.providers.codex.live-media-relay.udp-port-max'),
  A('advanced', 'codexLiveMediaRelayICEServers', 'oauth.providers.codex.live-media-relay.ice-servers', ['stun', 'turn', 'urls', 'username', 'credential']),
  // connectivity
  E('connectivity', 'githubToken', 'sections.server.github_token', 'server.github-token', { hint: 'sections.server.github_token_hint', keywords: ['GITHUB_TOKEN', 'GitHub', 'token'] }),
  S('trustedProxies', 'server.trusted-proxies'),
  S('discoveryEnabled', 'server.discovery.enabled'),
  S('discoveryServiceName', 'server.discovery.service-name'),
  S('discoveryServiceType', 'server.discovery.service-type', false),
  S('discoverySubtypes', 'server.discovery.subtypes'),
  S('discoveryInterfacesInclude', 'server.discovery.interfaces.include'),
  S('discoveryInterfacesExclude', 'server.discovery.interfaces.exclude'),
  S('discoveryAuthRequired', 'server.discovery.auth-required'),
  S('discoveryAdvertiseManagement', 'server.discovery.advertise-management'),
  E('connectivity', 'host', 'sections.server.host', 'server.host'),
  E('connectivity', 'port', 'sections.server.port', 'server.port'),
  E('connectivity', 'authDir', 'sections.auth.auth_dir', 'oauth.auth-dir'),
  E('connectivity', 'apiKeys', 'api_keys.label', 'access.api-keys', { keywords: ['api key', 'apikey', 'token'] }),
  E('connectivity', 'tlsEnable', 'sections.tls.enable', 'server.tls', { keywords: ['tls', 'ssl', 'https'] }),
  E('connectivity', 'tlsCert', 'sections.tls.cert', 'server.tls.cert', { keywords: ['tls', 'ssl', 'certificate'] }),
  E('connectivity', 'tlsKey', 'sections.tls.key', 'server.tls.key', { keywords: ['tls', 'ssl', 'private key'] }),
  E('connectivity', 'rmAllowRemote', 'sections.remote.allow_remote', 'management.allow-remote', { hint: 'sections.remote.allow_remote_desc' }),
  E('connectivity', 'rmDisableControlPanel', 'sections.remote.disable_panel', 'management.disable-control-panel'),
  E('connectivity', 'rmDisableAutoUpdatePanel', 'sections.remote.disable_auto_update_panel', 'management.disable-auto-update-panel', { hint: 'sections.remote.disable_auto_update_panel_desc' }),
  E('connectivity', 'rmSecretKey', 'sections.remote.secret_key', 'management.secret-key'),
  E('connectivity', 'rmPanelRepo', 'sections.remote.panel_repo', 'management.panel-github-repository'),
  // network
  E('network', 'proxyUrl', 'sections.network.proxy_url', 'requests.proxy-url'),
  E('network', 'requestRetry', 'sections.network.request_retry', 'routing.retry.request-retry'),
  E('network', 'maxRetryCredentials', 'sections.network.max_retry_credentials', 'routing.retry.max-retry-credentials', { hint: 'sections.network.max_retry_credentials_hint' }),
  E('network', 'maxRetryInterval', 'sections.network.max_retry_interval', 'routing.retry.max-retry-interval', { hint: 'sections.network.max_retry_interval_hint' }),
  E('network', 'authAutoRefreshWorkers', 'sections.network.auth_auto_refresh_workers', 'oauth.auth-auto-refresh-workers', { hint: 'sections.network.auth_auto_refresh_workers_hint' }),
  E('network', 'routingStrategy', 'sections.network.routing_strategy', 'routing.strategy', { keywords: ['round-robin', 'weighted-round-robin', 'wrr', 'fill-first'] }),
  E('network', 'disableImageGeneration', 'sections.network.disable_image_generation', 'multimedia.disable-image-generation', { keywords: ['false', 'true', 'chat', 'passthrough'] }),
  E('network', 'gptImage2BaseModel', 'sections.network.gpt_image_2_base_model', 'multimedia.gpt-image-2-base-model', { hint: 'sections.network.gpt_image_2_base_model_hint' }),
  E('network', 'routingSessionAffinityTTL', 'sections.network.session_affinity_ttl', 'routing.session-affinity-ttl'),
  E('network', 'forceModelPrefix', 'sections.network.force_model_prefix', 'routing.force-model-prefix', { hint: 'sections.network.force_model_prefix_desc' }),
  E('network', 'passthroughHeaders', 'sections.network.passthrough_headers', 'requests.passthrough-headers'),
  E('network', 'disableCooling', 'sections.network.disable_cooling', 'routing.cooldown.disable-cooling', { hint: 'sections.network.disable_cooling_desc' }),
  E('network', 'routingSessionAffinity', 'sections.network.session_affinity', 'routing.session-affinity'),
  E('network', 'wsAuth', 'sections.network.ws_auth', 'oauth.providers.aistudio.ws-auth', { hint: 'sections.network.ws_auth_desc', keywords: ['websocket'] }),
  // logging
  E('logging', 'debug', 'sections.system.debug', 'observability.logs.debug'),
  E('logging', 'commercialMode', 'sections.system.commercial_mode', 'server.commercial-mode', { hint: 'sections.system.commercial_mode_desc' }),
  E('logging', 'loggingToFile', 'sections.system.logging_to_file', 'observability.logs.logging-to-file'),
  E('logging', 'logsMaxTotalSizeMb', 'sections.system.logs_max_size', 'observability.logs.logs-max-total-size-mb'),
  E('logging', 'errorLogsMaxFiles', 'sections.system.error_logs_max_files', 'observability.logs.error-logs-max-files'),
  E('logging', 'redisUsageQueueRetentionSeconds', 'sections.system.redis_usage_retention', 'observability.usage.redis-usage-queue-retention-seconds', { hint: 'sections.system.redis_usage_retention_hint' }),
  E('logging', 'usageStatisticsEnabled', 'sections.system.usage_statistics_enabled', 'observability.usage.usage-statistics-enabled'),
  // streaming
  E('streaming', 'streamingKeepaliveSeconds', 'sections.streaming.keepalive_seconds', 'requests.streaming.keepalive-seconds'),
  E('streaming', 'streamingBootstrapRetries', 'sections.streaming.bootstrap_retries', 'requests.streaming.bootstrap-retries', { hint: 'sections.streaming.bootstrap_hint' }),
  E('streaming', 'streamingNonstreamKeepalive', 'sections.streaming.nonstream_keepalive', 'requests.nonstream-keepalive-interval', { hint: 'sections.streaming.nonstream_keepalive_hint' }),
  // advanced
  E('advanced', 'quotaAntigravityCredits', 'sections.advanced.antigravity_credits', 'oauth.providers.antigravity.antigravity-credits'),
  E('advanced', 'pluginsEnabled', 'sections.system.plugins_enabled', 'plugins', { hint: 'sections.system.plugins_enabled_desc' }),
  E('advanced', 'pluginStoreSources', 'sections.system.plugin_store_sources', 'plugins.store-sources', { hint: 'sections.system.plugin_store_sources_desc' }),
  E('advanced', 'pluginStoreAuth', 'sections.system.plugin_store_auth', 'plugins.store-auth', { hint: 'sections.system.plugin_store_auth_hint' }),
  E('advanced', 'antigravitySensitiveWordsReplace', 'sensitive_replacements.literal_title', 'oauth.providers.antigravity.sensitive-words-replace', { keywords: ['antigravity', 'replacement', 'RE2'] }),
  E('advanced', 'antigravitySensitivePatternsReplace', 'sensitive_replacements.pattern_title', 'oauth.providers.antigravity.sensitive-patterns-replace', { keywords: ['antigravity', 'replacement', 'RE2'] }),
  E('advanced', 'devinSensitiveWordsReplace', 'sensitive_replacements.literal_title', 'oauth.providers.devin.sensitive-words-replace', { keywords: ['devin', 'replacement', 'RE2'] }),
  E('advanced', 'devinSensitivePatternsReplace', 'sensitive_replacements.pattern_title', 'oauth.providers.devin.sensitive-patterns-replace', { keywords: ['devin', 'replacement', 'RE2'] }),
  E('advanced', 'antigravitySensitiveWords', 'sections.system.antigravity_sensitive_words', 'oauth.providers.antigravity.sensitive-words', { hint: 'sections.system.antigravity_sensitive_words_desc', keywords: ['antigravity', 'obfuscate', 'zero-width'] }),
  E('advanced', 'devinSensitiveWords', 'sections.system.devin_sensitive_words', 'oauth.providers.devin.sensitive-words', { hint: 'sections.system.devin_sensitive_words_desc', keywords: ['devin', 'system prompt', 'remove line', 'obfuscate', 'zero-width'] }),
  E('advanced', 'antigravitySignatureCacheEnabled', 'sections.system.antigravity_signature_cache', 'oauth.providers.antigravity.signature-cache-enabled', { hint: 'sections.system.antigravity_signature_cache_desc' }),
  E('advanced', 'antigravitySignatureBypassStrict', 'sections.system.antigravity_signature_strict', 'oauth.providers.antigravity.signature-bypass-strict', { hint: 'sections.system.antigravity_signature_strict_desc' }),
  E('advanced', 'claudeHeaderUserAgent', 'sections.headers.user_agent', 'upstream.claude.header-defaults.user-agent', { qualifier: 'sections.headers.claude_title', keywords: ['claude'] }),
  E('advanced', 'claudeHeaderPackageVersion', 'sections.headers.package_version', 'upstream.claude.header-defaults.package-version', { qualifier: 'sections.headers.claude_title', keywords: ['claude'] }),
  E('advanced', 'claudeHeaderRuntimeVersion', 'sections.headers.runtime_version', 'upstream.claude.header-defaults.runtime-version', { qualifier: 'sections.headers.claude_title', keywords: ['claude'] }),
  E('advanced', 'claudeHeaderOs', 'sections.headers.os', 'upstream.claude.header-defaults.os', { qualifier: 'sections.headers.claude_title', keywords: ['claude'] }),
  E('advanced', 'claudeHeaderArch', 'sections.headers.arch', 'upstream.claude.header-defaults.arch', { qualifier: 'sections.headers.claude_title', keywords: ['claude'] }),
  E('advanced', 'claudeHeaderTimeout', 'sections.headers.timeout', 'upstream.claude.header-defaults.timeout', { qualifier: 'sections.headers.claude_title', keywords: ['claude'] }),
  E('advanced', 'claudeHeaderStabilizeDeviceProfile', 'sections.headers.stabilize_device', 'upstream.claude.header-defaults.stabilize-device-profile', { qualifier: 'sections.headers.claude_title', hint: 'sections.headers.stabilize_device_desc', keywords: ['claude'] }),
  E('advanced', 'codexHeaderUserAgent', 'sections.headers.user_agent', 'oauth.providers.codex.header-defaults.user-agent', { qualifier: 'sections.headers.codex_title', keywords: ['codex'] }),
  E('advanced', 'codexHeaderBetaFeatures', 'sections.headers.beta_features', 'oauth.providers.codex.header-defaults.beta-features', { qualifier: 'sections.headers.codex_title', keywords: ['codex'] }),
  // payload
  E('payload', 'payloadDefaultRules', 'sections.payload.default_rules', 'requests.payload.default', { keywords: ['payload', 'rule'] }),
  E('payload', 'payloadDefaultRawRules', 'sections.payload.default_raw_rules', 'requests.payload.default-raw', { keywords: ['payload', 'rule', 'json'] }),
  E('payload', 'payloadOverrideRules', 'sections.payload.override_rules', 'requests.payload.override', { keywords: ['payload', 'rule'] }),
  E('payload', 'payloadOverrideRawRules', 'sections.payload.override_raw_rules', 'requests.payload.override-raw', { keywords: ['payload', 'rule', 'json'] }),
  E('payload', 'payloadReplaceRules', 'payload_replace.title', 'requests.payload.replace', { keywords: ['payload', 'rule', 'replace', 'replacements', 'user', 'system', 'developer', 'paths', 'positions', 'literal', 'regex'] }),
  E('payload', 'payloadFilterRules', 'sections.payload.filter_rules', 'requests.payload.filter', { keywords: ['payload', 'rule', 'filter'] }),
];

const MAX_RESULTS = 8;

export function searchConfigFields(query: string, t: Translate): ConfigFieldSearchEntry[] {
  const q = query.trim().toLowerCase();
  if (!q) return [];
  const scored: { entry: ConfigFieldSearchEntry; score: number }[] = [];
  for (const entry of CONFIG_FIELD_SEARCH_INDEX) {
    const label = t(entry.labelKey).toLowerCase();
    const qualifier = entry.qualifierKey ? t(entry.qualifierKey).toLowerCase() : '';
    const hint = entry.hintKey ? t(entry.hintKey).toLowerCase() : '';
    const yaml = (entry.yamlKeys ?? []).join('.').toLowerCase();
    const keywords = (entry.keywords ?? []).join(' ').toLowerCase();
    let score = Infinity;
    if (label.startsWith(q)) score = 0;
    else if (label.includes(q)) score = 1;
    else if (qualifier.includes(q) || keywords.includes(q)) score = 2;
    else if (yaml.includes(q)) score = 3;
    else if (hint.includes(q)) score = 4;
    if (Number.isFinite(score)) scored.push({ entry, score });
  }
  scored.sort((a, b) => a.score - b.score);
  return scored.slice(0, MAX_RESULTS).map((item) => item.entry);
}
