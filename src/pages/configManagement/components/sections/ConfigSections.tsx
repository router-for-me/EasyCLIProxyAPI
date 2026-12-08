import { useId, useMemo, useState, type ReactNode, type SyntheticEvent } from 'react';
import { useTranslation } from '../../translation';
import { Collapsible } from '../../primitives';
import { LiteralReplacementEditor, PatternReplacementEditor } from '../../SensitiveReplacementEditor';
import { CONFIG_TAB_ICONS, SECTION_INDEX_LABELS, type ConfigTabId } from '../../constants';
import type { ConfigSectionProps } from '../../types';
import type {
  DisableImageGenerationMode,
  RoutingStrategy,
  VisualConfigFieldPath,
  VisualConfigValues,
} from '../../visualConfig';
import { getPayloadReplaceValidationError, hasPayloadParamValidationErrors } from '../../useVisualConfig';
import { SectionCard } from '../SectionCard';
import {
  BlockSetting,
  FieldAnchor,
  FieldHint,
  FieldStack,
  SettingCell,
  SettingList,
  TextSetting,
  ToggleSetting,
  SelectSetting,
} from '../fields/FieldPrimitives';
import { ApiKeysCardEditor } from '../blocks/ApiKeysCardEditor';
import { CodexLiveICEServersEditor } from '../blocks/CodexLiveICEServersEditor';
import { GitHubTokenField } from '../blocks/GitHubTokenField';
import { PayloadFilterRulesEditor, PayloadRulesEditor } from '../blocks/PayloadRulesEditor';
import { PayloadReplaceRulesEditor } from '../blocks/PayloadReplaceRulesEditor';
import { PluginStoreAuthEditor } from '../blocks/PluginStoreAuthEditor';
import { StringListEditor } from '../blocks/StringListEditor';
import { getValidationMessage } from '../blocks/shared';

type BoolKey = { [K in keyof VisualConfigValues]: VisualConfigValues[K] extends boolean ? K : never }[keyof VisualConfigValues];
type StrKey = { [K in keyof VisualConfigValues]: VisualConfigValues[K] extends string ? K : never }[keyof VisualConfigValues];
type ListKey = { [K in keyof VisualConfigValues]: VisualConfigValues[K] extends string[] ? K : never }[keyof VisualConfigValues];

type FieldSpec =
  | {
      kind: 'toggle';
      key: BoolKey;
      label: string;
      desc?: string | readonly string[];
      keepDesc?: boolean;
      wide?: boolean;
    }
  | {
      kind: 'text';
      key: StrKey;
      label: string;
      desc?: string;
      placeholder?: string;
      placeholderKey?: string;
      type?: 'text' | 'number' | 'password';
      size?: 'sm' | 'md' | 'lg';
      wide?: boolean;
      min?: number;
      max?: number;
      autoComplete?: string;
      err?: VisualConfigFieldPath;
    }
  | {
      kind: 'list';
      key: ListKey;
      label: string;
      desc?: string | readonly string[];
      keepDesc?: boolean;
      placeholder?: string;
      placeholderKey?: string;
      err?: VisualConfigFieldPath;
    };

const V = (k: string) => `config_management.visual.${k}`;
const addSpec = <K extends BoolKey | StrKey>(
  kind: 'toggle' | 'text',
  key: K,
  opts?: Partial<Extract<FieldSpec, { kind: typeof kind }>>,
): FieldSpec =>
  ({
    kind,
    key,
    label: V(`additions.${key}.label`),
    desc: V(`additions.${key}.hint`),
    ...opts,
  }) as FieldSpec;

const srvSpec = <K extends BoolKey | StrKey | ListKey>(
  kind: 'toggle' | 'text' | 'list',
  key: K,
  opts?: Partial<FieldSpec>,
): FieldSpec =>
  ({
    kind,
    key,
    label: V(`serverExtras.${key}.label`),
    desc: V(`serverExtras.${key}.hint`),
    ...opts,
  }) as FieldSpec;

const HOST_SPEC: FieldSpec = { kind: 'text', key: 'host', label: V('sections.server.host'), placeholder: '0.0.0.0' };
const PORT_SPEC: FieldSpec = { kind: 'text', key: 'port', label: V('sections.server.port'), type: 'number', size: 'sm', placeholder: '8317', err: 'port' };
const PROXY_SPEC: FieldSpec = { kind: 'text', key: 'proxyUrl', label: V('sections.network.proxy_url'), size: 'lg', wide: true, placeholder: 'socks5://user:pass@127.0.0.1:1080/' };
const DEBUG_SPEC: FieldSpec = { kind: 'toggle', key: 'debug', label: V('sections.system.debug') };
const LOG_FILE_SPEC: FieldSpec = { kind: 'toggle', key: 'loggingToFile', label: V('sections.system.logging_to_file') };

function renderSpecs(specs: readonly FieldSpec[], ctx: ConfigSectionProps & { t: (k: string) => string }): ReactNode[] {
  const { values, validationErrors, disabled, onChange, t } = ctx;
  const renderDesc = (desc?: string | readonly string[]) => {
    if (!desc) return undefined;
    if (typeof desc === 'string') return t(desc);
    return (
      <>
        {desc.map((key, i) => (
          <span key={key}>
            {i > 0 ? <br /> : null}
            {t(key)}
          </span>
        ))}
      </>
    );
  };

  return specs.map((spec) => {
    if (spec.kind === 'toggle') {
      return (
        <ToggleSetting
          key={spec.key}
          fieldId={spec.key}
          wide={spec.wide}
          label={t(spec.label)}
          description={renderDesc(spec.desc)}
          keepDescriptionVisible={spec.keepDesc}
          checked={values[spec.key]}
          disabled={disabled}
          onChange={(val) => onChange({ [spec.key]: val })}
        />
      );
    }
    if (spec.kind === 'list') {
      const label = t(spec.label);
      return (
        <BlockSetting
          key={spec.key}
          fieldId={spec.key}
          label={label}
          description={renderDesc(spec.desc)}
          keepDescriptionVisible={spec.keepDesc}
          error={spec.err ? getValidationMessage(t, validationErrors?.[spec.err]) : undefined}
        >
          <StringListEditor
            value={values[spec.key]}
            disabled={disabled}
            placeholder={spec.placeholderKey ? t(spec.placeholderKey) : spec.placeholder}
            inputAriaLabel={label}
            onChange={(val) => onChange({ [spec.key]: val })}
          />
        </BlockSetting>
      );
    }
    return (
      <TextSetting
        key={spec.key}
        fieldId={spec.key}
        wide={spec.wide}
        size={spec.size}
        type={spec.type}
        min={spec.min}
        max={spec.max}
        autoComplete={spec.autoComplete}
        label={t(spec.label)}
        description={spec.desc ? t(spec.desc) : undefined}
        placeholder={spec.placeholderKey ? t(spec.placeholderKey) : spec.placeholder}
        value={values[spec.key]}
        disabled={disabled}
        error={spec.err ? getValidationMessage(t, validationErrors?.[spec.err]) : undefined}
        onChange={(val) => onChange({ [spec.key]: val })}
      />
    );
  });
}

function ApiKeysBlock({ values, disabled, onChange }: Pick<ConfigSectionProps, 'values' | 'disabled' | 'onChange'>) {
  return (
    <SettingList>
      <SettingCell fieldId="apiKeys">
        <ApiKeysCardEditor value={values.apiKeysText} disabled={disabled} onChange={(apiKeysText) => onChange({ apiKeysText })} />
      </SettingCell>
    </SettingList>
  );
}

// ---------- Declarative Section Field Tables ----------

const DISCOVERY_SPECS: readonly FieldSpec[] = [
  srvSpec('toggle', 'discoveryEnabled', { wide: true, desc: [V('serverExtras.discoveryEnabled.hint'), V('serverExtras.discoveryHint')] }),
  srvSpec('text', 'discoveryServiceName'),
  { kind: 'text', key: 'discoveryServiceType', label: V('serverExtras.discoveryServiceType.label'), placeholder: '_ai-gateway._tcp', err: 'discoveryServiceType' },
  srvSpec('list', 'discoverySubtypes', { placeholder: '_responses' }),
  srvSpec('list', 'discoveryInterfacesInclude', { placeholder: 'en*' }),
  srvSpec('list', 'discoveryInterfacesExclude', { placeholder: 'en*' }),
  srvSpec('toggle', 'discoveryAuthRequired'),
  srvSpec('toggle', 'discoveryAdvertiseManagement'),
];

const NETWORK_TOP_BEFORE_SELECT: readonly FieldSpec[] = [
  PROXY_SPEC,
  { kind: 'text', key: 'requestRetry', size: 'sm', type: 'number', placeholder: '3', label: V('sections.network.request_retry'), err: 'requestRetry' },
  { kind: 'text', key: 'maxRetryCredentials', size: 'sm', type: 'number', placeholder: '0', label: V('sections.network.max_retry_credentials'), desc: V('sections.network.max_retry_credentials_hint'), err: 'maxRetryCredentials' },
  { kind: 'text', key: 'maxRetryInterval', size: 'sm', type: 'number', placeholder: '30', label: V('sections.network.max_retry_interval'), desc: V('sections.network.max_retry_interval_hint'), err: 'maxRetryInterval' },
  { kind: 'text', key: 'authAutoRefreshWorkers', size: 'sm', type: 'number', placeholder: '16', label: V('sections.network.auth_auto_refresh_workers'), desc: V('sections.network.auth_auto_refresh_workers_hint'), err: 'authAutoRefreshWorkers' },
];

const NETWORK_TOP_AFTER_SELECT: readonly FieldSpec[] = [
  { kind: 'text', key: 'gptImage2BaseModel', placeholder: 'gpt-5.4-mini', label: V('sections.network.gpt_image_2_base_model'), desc: V('sections.network.gpt_image_2_base_model_hint') },
  { kind: 'text', key: 'routingSessionAffinityTTL', size: 'sm', placeholder: '1h', label: V('sections.network.session_affinity_ttl') },
];

const NETWORK_BOTTOM_SPECS: readonly FieldSpec[] = [
  addSpec('toggle', 'routingSessionAffinitySubagents'),
  addSpec('toggle', 'saveCooldownStatus'),
  addSpec('text', 'transientErrorCooldownSeconds', { size: 'sm', type: 'number', err: 'transientErrorCooldownSeconds' }),
  addSpec('text', 'videoResultAuthCacheTTL', { size: 'sm', err: 'videoResultAuthCacheTTL' }),
  { kind: 'toggle', key: 'forceModelPrefix', label: V('sections.network.force_model_prefix'), desc: V('sections.network.force_model_prefix_desc') },
  { kind: 'toggle', key: 'passthroughHeaders', label: V('sections.network.passthrough_headers') },
  { kind: 'toggle', key: 'disableCooling', label: V('sections.network.disable_cooling'), desc: V('sections.network.disable_cooling_desc') },
  { kind: 'toggle', key: 'routingSessionAffinity', label: V('sections.network.session_affinity') },
  { kind: 'toggle', key: 'wsAuth', label: V('sections.network.ws_auth'), desc: V('sections.network.ws_auth_desc') },
];

const LOGGING_NUM_SPECS: readonly FieldSpec[] = [
  { kind: 'text', key: 'logsMaxTotalSizeMb', size: 'sm', type: 'number', placeholder: '0', label: V('sections.system.logs_max_size'), err: 'logsMaxTotalSizeMb' },
  { kind: 'text', key: 'errorLogsMaxFiles', size: 'sm', type: 'number', placeholder: '10', label: V('sections.system.error_logs_max_files'), err: 'errorLogsMaxFiles' },
  { kind: 'text', key: 'redisUsageQueueRetentionSeconds', size: 'sm', type: 'number', min: 1, max: 3600, placeholder: '60', label: V('sections.system.redis_usage_retention'), desc: V('sections.system.redis_usage_retention_hint'), err: 'redisUsageQueueRetentionSeconds' },
];

const OAUTH_GROUPS: readonly { title: string; specs: readonly FieldSpec[] }[] = [
  {
    title: V('additions.claudeTitle'),
    specs: [
      addSpec('toggle', 'claudeModelLevelCooling'),
      addSpec('toggle', 'claudeDisableCloakMode'),
      addSpec('toggle', 'claudeCodeDisableCloakingModelList'),
    ],
  },
  {
    title: V('additions.codexTitle'),
    specs: [
      addSpec('toggle', 'codexDisableCloaking'),
      addSpec('toggle', 'codexModelLevelCooling'),
      addSpec('toggle', 'codexStreamBootstrapBuffering'),
      addSpec('text', 'codexStreamBootstrapTimeout', { size: 'sm', err: 'codexStreamBootstrapTimeout' }),
      addSpec('toggle', 'codexOptimizeMultiAgentV2'),
      addSpec('toggle', 'codexOrphanDelegationCompatibility'),
      addSpec('toggle', 'codexResponseSteering'),
    ],
  },
  {
    title: V('additions.antigravityTitle'),
    specs: [
      addSpec('toggle', 'antigravityConnectionPoolEnabled', { wide: true }),
      addSpec('text', 'antigravityConnectionPoolIdleTimeout', { size: 'sm', err: 'antigravityConnectionPoolIdleTimeout' }),
      addSpec('text', 'antigravityConnectionPoolMaxIdleConnsPerHost', { size: 'sm', type: 'number', err: 'antigravityConnectionPoolMaxIdleConnsPerHost' }),
    ],
  },
  {
    title: V('additions.xaiTitle'),
    specs: [addSpec('toggle', 'xaiInjectXSearch')],
  },
];

const LIVE_RELAY_SPECS: readonly FieldSpec[] = [
  addSpec('toggle', 'codexLiveMediaRelayEnabled'),
  addSpec('text', 'codexLiveMediaRelayMaxSessions', { size: 'sm', type: 'number', err: 'codexLiveMediaRelayMaxSessions' }),
  addSpec('toggle', 'codexLiveMediaRelayDisablePrivateRemoteIPs'),
  addSpec('text', 'codexLiveMediaRelayPublicIP', { err: 'codexLiveMediaRelayPublicIP' }),
  addSpec('text', 'codexLiveMediaRelayUDPPortMin', { size: 'sm', type: 'number', err: 'codexLiveMediaRelayUDPPortMin' }),
  addSpec('text', 'codexLiveMediaRelayUDPPortMax', { size: 'sm', type: 'number', err: 'codexLiveMediaRelayUDPPortMax' }),
];

const CLAUDE_HEADERS_SPECS: readonly FieldSpec[] = [
  { kind: 'text', key: 'claudeHeaderUserAgent', size: 'lg', placeholder: 'claude-cli/2.1.44 (external, sdk-cli)', label: V('sections.headers.user_agent') },
  { kind: 'text', key: 'claudeHeaderPackageVersion', size: 'sm', placeholder: '0.74.0', label: V('sections.headers.package_version') },
  { kind: 'text', key: 'claudeHeaderRuntimeVersion', size: 'sm', placeholder: 'v24.3.0', label: V('sections.headers.runtime_version') },
  { kind: 'text', key: 'claudeHeaderOs', size: 'sm', placeholder: 'MacOS', label: V('sections.headers.os') },
  { kind: 'text', key: 'claudeHeaderArch', size: 'sm', placeholder: 'arm64', label: V('sections.headers.arch') },
  addSpec('text', 'claudeHeaderTimezone', { err: 'claudeHeaderTimezone' }),
  { kind: 'text', key: 'claudeHeaderTimeout', size: 'sm', placeholder: '600', label: V('sections.headers.timeout') },
  { kind: 'toggle', key: 'claudeHeaderStabilizeDeviceProfile', label: V('sections.headers.stabilize_device'), desc: V('sections.headers.stabilize_device_desc') },
];

const CODEX_HEADERS_SPECS: readonly FieldSpec[] = [
  { kind: 'text', key: 'codexHeaderUserAgent', size: 'lg', placeholder: 'codex_cli_rs/0.114.0 (Mac OS 14.2.0; x86_64) vscode/1.111.0', label: V('sections.headers.user_agent') },
  { kind: 'text', key: 'codexHeaderBetaFeatures', placeholder: 'multi_agent', label: V('sections.headers.beta_features') },
];

function SensitiveReplacementList({
  prefix,
  values,
  disabled,
  onChange,
  t,
}: ConfigSectionProps & { prefix: 'antigravity' | 'devin'; t: (k: string) => string }) {
  const wordsKey = `${prefix}SensitiveWordsReplace` as const;
  const patternsKey = `${prefix}SensitivePatternsReplace` as const;
  return (
    <SettingList title={t('sensitive_replacements.group_title')}>
      <BlockSetting fieldId={wordsKey} label={t('sensitive_replacements.literal_title')} description={t('sensitive_replacements.literal_hint')}>
        {({ describedBy }) => (
          <LiteralReplacementEditor value={values[wordsKey]} onChange={(v) => onChange({ [wordsKey]: v })} disabled={disabled} describedBy={describedBy} />
        )}
      </BlockSetting>
      <BlockSetting fieldId={patternsKey} label={t('sensitive_replacements.pattern_title')} description={t('sensitive_replacements.pattern_hint')} keepDescriptionVisible>
        {({ describedBy }) => (
          <PatternReplacementEditor value={values[patternsKey]} onChange={(v) => onChange({ [patternsKey]: v })} disabled={disabled} describedBy={describedBy} />
        )}
      </BlockSetting>
    </SettingList>
  );
}

type ValidatedPayloadGroup =
  | 'payloadDefaultRules'
  | 'payloadDefaultRawRules'
  | 'payloadOverrideRules'
  | 'payloadOverrideRawRules'
  | 'payloadReplaceRules';

function SectionPayloadBody({ values, disabled, onChange, t }: ConfigSectionProps & { t: (k: string) => string }) {
  const [opened, setOpened] = useState<Partial<Record<ValidatedPayloadGroup, boolean>>>({});
  const groupErrors = useMemo<Record<ValidatedPayloadGroup, boolean>>(
    () => ({
      payloadDefaultRules: hasPayloadParamValidationErrors(values.payloadDefaultRules),
      payloadDefaultRawRules: hasPayloadParamValidationErrors(values.payloadDefaultRawRules),
      payloadOverrideRules: hasPayloadParamValidationErrors(values.payloadOverrideRules),
      payloadOverrideRawRules: hasPayloadParamValidationErrors(values.payloadOverrideRawRules),
      payloadReplaceRules: values.payloadReplaceRules.some((r) => Boolean(getPayloadReplaceValidationError(r))),
    }),
    [values.payloadDefaultRules, values.payloadDefaultRawRules, values.payloadOverrideRules, values.payloadOverrideRawRules, values.payloadReplaceRules],
  );
  const groupProps = (group: ValidatedPayloadGroup) => ({
    open: Boolean(opened[group]) || groupErrors[group],
    onToggle: (event: SyntheticEvent<HTMLDetailsElement>) => {
      const next = event.currentTarget.open;
      setOpened((cur) => (cur[group] === next ? cur : { ...cur, [group]: next }));
    },
  });

  const ruleGroups: readonly { key: Exclude<ValidatedPayloadGroup, 'payloadReplaceRules'>; label: string; rawJsonValues?: boolean; protocolFirst?: boolean }[] = [
    { key: 'payloadDefaultRules', label: V('sections.payload.default_rules') },
    { key: 'payloadDefaultRawRules', label: V('sections.payload.default_raw_rules'), rawJsonValues: true },
    { key: 'payloadOverrideRules', label: V('sections.payload.override_rules'), protocolFirst: true },
    { key: 'payloadOverrideRawRules', label: V('sections.payload.override_raw_rules'), protocolFirst: true, rawJsonValues: true },
  ];

  return (
    <FieldStack>
      {ruleGroups.map(({ key, label, rawJsonValues, protocolFirst }) => (
        <FieldAnchor key={key} fieldId={key}>
          <Collapsible label={t(label)} {...groupProps(key)}>
            <PayloadRulesEditor
              value={values[key]}
              disabled={disabled}
              rawJsonValues={rawJsonValues}
              protocolFirst={protocolFirst}
              onChange={(next) => onChange({ [key]: next })}
            />
          </Collapsible>
        </FieldAnchor>
      ))}
      <FieldAnchor fieldId="payloadReplaceRules">
        <Collapsible label={t(V('payload_replace.title'))} {...groupProps('payloadReplaceRules')}>
          <PayloadReplaceRulesEditor value={values.payloadReplaceRules} disabled={disabled} onChange={(payloadReplaceRules) => onChange({ payloadReplaceRules })} />
        </Collapsible>
      </FieldAnchor>
      <FieldAnchor fieldId="payloadFilterRules">
        <Collapsible label={t(V('sections.payload.filter_rules'))}>
          <PayloadFilterRulesEditor value={values.payloadFilterRules} disabled={disabled} onChange={(payloadFilterRules) => onChange({ payloadFilterRules })} />
        </Collapsible>
      </FieldAnchor>
    </FieldStack>
  );
}

export function ConfigSection({ section, ...props }: ConfigSectionProps & { section: ConfigTabId }) {
  const { t } = useTranslation();
  const oauthScopeId = useId();
  const { values, validationErrors, disabled, animateIn, headerAction, onChange } = props;
  const ctx = { ...props, t };
  const Icon = CONFIG_TAB_ICONS[section];
  const indexLabel = section === 'common' ? undefined : SECTION_INDEX_LABELS[section];

  const renderBody = (): ReactNode => {
    switch (section) {
      case 'common':
        return (
          <>
            <SettingList>{renderSpecs([HOST_SPEC, PORT_SPEC, PROXY_SPEC], ctx)}</SettingList>
            <ApiKeysBlock values={values} disabled={disabled} onChange={onChange} />
            <SettingList>{renderSpecs([DEBUG_SPEC, LOG_FILE_SPEC], ctx)}</SettingList>
          </>
        );

      case 'connectivity':
        return (
          <>
            <SettingList>
              {renderSpecs(
                [HOST_SPEC, PORT_SPEC, { kind: 'text', key: 'authDir', size: 'lg', placeholder: '~/.cli-proxy-api', label: V('sections.auth.auth_dir') }],
                ctx,
              )}
            </SettingList>
            <ApiKeysBlock values={values} disabled={disabled} onChange={onChange} />
            <SettingList>
              <BlockSetting
                fieldId="githubToken"
                label={t(V('sections.server.github_token'))}
                description={t(V('sections.server.github_token_hint'))}
              >
                {({ describedBy }) => (
                  <GitHubTokenField
                    value={values.githubToken}
                    disabled={disabled}
                    describedBy={describedBy}
                    onChange={(githubToken) => onChange({ githubToken })}
                  />
                )}
              </BlockSetting>
              {renderSpecs(
                [srvSpec('list', 'trustedProxies', { keepDesc: true, placeholder: '192.168.0.0/24', err: 'trustedProxies' })],
                ctx,
              )}
            </SettingList>
            <Collapsible label={t(V('sections.tls.title'))} defaultOpen={false}>
              <SettingList>
                {renderSpecs(
                  [
                    { kind: 'toggle', key: 'tlsEnable', wide: true, label: V('sections.tls.enable') },
                    ...(values.tlsEnable
                      ? ([
                          { kind: 'text', key: 'tlsCert', size: 'lg', placeholder: '/path/to/cert.pem', label: V('sections.tls.cert') },
                          { kind: 'text', key: 'tlsKey', size: 'lg', placeholder: '/path/to/key.pem', label: V('sections.tls.key') },
                        ] as const)
                      : []),
                  ],
                  ctx,
                )}
              </SettingList>
            </Collapsible>
            <Collapsible label={t(V('sections.remote.title'))} defaultOpen={false}>
              <FieldStack>
                <SettingList>
                  {renderSpecs(
                    [
                      { kind: 'toggle', key: 'rmAllowRemote', keepDesc: true, label: V('sections.remote.allow_remote'), desc: V('sections.remote.allow_remote_desc') },
                      { kind: 'toggle', key: 'rmDisableControlPanel', label: V('sections.remote.disable_panel') },
                      { kind: 'toggle', key: 'rmDisableAutoUpdatePanel', label: V('sections.remote.disable_auto_update_panel'), desc: V('sections.remote.disable_auto_update_panel_desc') },
                    ],
                    ctx,
                  )}
                </SettingList>
                <SettingList>
                  {renderSpecs(
                    [
                      { kind: 'text', key: 'rmSecretKey', type: 'password', label: V('sections.remote.secret_key'), placeholderKey: V('sections.remote.secret_key_placeholder') },
                      { kind: 'text', key: 'rmPanelRepo', size: 'lg', label: V('sections.remote.panel_repo'), placeholder: 'https://github.com/router-for-me/Cli-Proxy-API-Management-Center' },
                    ],
                    ctx,
                  )}
                </SettingList>
              </FieldStack>
            </Collapsible>
            <Collapsible label={t(V('serverExtras.discoveryTitle'))} defaultOpen={false}>
              <SettingList>{renderSpecs(DISCOVERY_SPECS, ctx)}</SettingList>
            </Collapsible>
          </>
        );

      case 'network': {
        const routingOptions: Array<{ value: RoutingStrategy; label: string }> = [
          { value: 'round-robin', label: t(V('sections.network.strategy_round_robin')) },
          { value: 'weighted-round-robin', label: t(V('sections.network.strategy_weighted_round_robin')) },
          { value: 'fill-first', label: t(V('sections.network.strategy_fill_first')) },
        ];
        const imageOptions: Array<{ value: DisableImageGenerationMode; label: string }> = [
          { value: 'false', label: t(V('sections.network.disable_image_generation_false')) },
          { value: 'true', label: t(V('sections.network.disable_image_generation_true')) },
          { value: 'chat', label: t(V('sections.network.disable_image_generation_chat')) },
          { value: 'passthrough', label: t(V('sections.network.disable_image_generation_passthrough')) },
        ];
        return (
          <>
            <SettingList>
              {renderSpecs(NETWORK_TOP_BEFORE_SELECT, ctx)}
              <SelectSetting
                fieldId="routingStrategy"
                label={t(V('sections.network.routing_strategy'))}
                value={values.routingStrategy}
                options={routingOptions}
                disabled={disabled}
                onChange={(routingStrategy) => onChange({ routingStrategy })}
              />
              <SelectSetting
                fieldId="disableImageGeneration"
                label={t(V('sections.network.disable_image_generation'))}
                value={values.disableImageGeneration}
                options={imageOptions}
                disabled={disabled}
                onChange={(disableImageGeneration) => onChange({ disableImageGeneration })}
              />
              {renderSpecs(NETWORK_TOP_AFTER_SELECT, ctx)}
            </SettingList>
            <SettingList>{renderSpecs(NETWORK_BOTTOM_SPECS, ctx)}</SettingList>
          </>
        );
      }

      case 'logging':
        return (
          <>
            <SettingList>
              {renderSpecs(
                [
                  DEBUG_SPEC,
                  { kind: 'toggle', key: 'commercialMode', label: V('sections.system.commercial_mode'), desc: V('sections.system.commercial_mode_desc') },
                  LOG_FILE_SPEC,
                ],
                ctx,
              )}
            </SettingList>
            <SettingList>{renderSpecs(LOGGING_NUM_SPECS, ctx)}</SettingList>
            <SettingList>{renderSpecs([{ kind: 'toggle', key: 'usageStatisticsEnabled', label: V('sections.system.usage_statistics_enabled') }], ctx)}</SettingList>
          </>
        );

      case 'streaming': {
        const { streaming } = values;
        const keepaliveError = getValidationMessage(t, validationErrors?.['streaming.keepaliveSeconds']);
        const nonstreamError = getValidationMessage(t, validationErrors?.['streaming.nonstreamKeepaliveInterval']);
        const disabledBadge = t(V('sections.streaming.disabled'));
        return (
          <>
            <SettingList>
              <TextSetting
                fieldId="streamingKeepaliveSeconds"
                size="sm"
                type="number"
                placeholder="0"
                label={t(V('sections.streaming.keepalive_seconds'))}
                value={streaming.keepaliveSeconds}
                disabled={disabled}
                error={keepaliveError}
                adornment={!keepaliveError && Number(streaming.keepaliveSeconds) <= 0 ? disabledBadge : undefined}
                onChange={(keepaliveSeconds) => onChange({ streaming: { ...streaming, keepaliveSeconds } })}
              />
              <TextSetting
                fieldId="streamingBootstrapRetries"
                size="sm"
                type="number"
                placeholder="1"
                label={t(V('sections.streaming.bootstrap_retries'))}
                description={t(V('sections.streaming.bootstrap_hint'))}
                value={streaming.bootstrapRetries}
                disabled={disabled}
                error={getValidationMessage(t, validationErrors?.['streaming.bootstrapRetries'])}
                onChange={(bootstrapRetries) => onChange({ streaming: { ...streaming, bootstrapRetries } })}
              />
            </SettingList>
            <SettingList>
              <TextSetting
                fieldId="streamingNonstreamKeepalive"
                size="sm"
                type="number"
                placeholder="0"
                label={t(V('sections.streaming.nonstream_keepalive'))}
                description={t(V('sections.streaming.nonstream_keepalive_hint'))}
                value={streaming.nonstreamKeepaliveInterval}
                disabled={disabled}
                error={nonstreamError}
                adornment={!nonstreamError && Number(streaming.nonstreamKeepaliveInterval) <= 0 ? disabledBadge : undefined}
                onChange={(nonstreamKeepaliveInterval) => onChange({ streaming: { ...streaming, nonstreamKeepaliveInterval } })}
              />
            </SettingList>
          </>
        );
      }

      case 'advanced':
        return (
          <>
            <Collapsible label={t(V('additions.oauthTitle'))} aria-describedby={oauthScopeId}>
              <FieldStack>
                <FieldHint id={oauthScopeId}>{t(V('additions.oauthHint'))}</FieldHint>
                {OAUTH_GROUPS.map((group) => (
                  <SettingList key={group.title} title={t(group.title)}>
                    {renderSpecs(group.specs, ctx)}
                  </SettingList>
                ))}
                <SettingList title={t(V('additions.liveRelayTitle'))}>
                  {renderSpecs(LIVE_RELAY_SPECS, ctx)}
                  <BlockSetting
                    fieldId="codexLiveMediaRelayICEServers"
                    label={t(V('additions.codexLiveMediaRelayICEServers.label'))}
                    description={t(V('additions.codexLiveMediaRelayICEServers.hint'))}
                    keepDescriptionVisible
                    error={getValidationMessage(t, validationErrors?.codexLiveMediaRelayICEServers)}
                  >
                    {({ describedBy, invalid }) => (
                      <CodexLiveICEServersEditor
                        value={values.codexLiveMediaRelayICEServers}
                        disabled={disabled}
                        describedBy={describedBy}
                        invalid={invalid}
                        onChange={(codexLiveMediaRelayICEServers) => onChange({ codexLiveMediaRelayICEServers })}
                      />
                    )}
                  </BlockSetting>
                </SettingList>
              </FieldStack>
            </Collapsible>

            <Collapsible label={t(V('sections.advanced.plugins_title'))} defaultOpen={false}>
              <FieldStack>
                <SettingList>{renderSpecs([{ kind: 'toggle', key: 'pluginsEnabled', label: V('sections.system.plugins_enabled'), desc: V('sections.system.plugins_enabled_desc') }], ctx)}</SettingList>
                <SettingList title={t(V('sections.system.plugin_store_sources'))} description={t(V('sections.system.plugin_store_sources_desc'))}>
                  {renderSpecs([{ kind: 'list', key: 'pluginStoreSources', label: V('sections.system.plugin_store_sources_label'), placeholderKey: V('sections.system.plugin_store_sources_placeholder') }], ctx)}
                </SettingList>
                <SettingList title={t(V('sections.system.plugin_store_auth'))} description={t(V('sections.system.plugin_store_auth_hint'))} keepDescriptionVisible>
                  <SettingCell fieldId="pluginStoreAuth">
                    <PluginStoreAuthEditor value={values.pluginStoreAuth} disabled={disabled} onChange={(pluginStoreAuth) => onChange({ pluginStoreAuth })} />
                  </SettingCell>
                </SettingList>
              </FieldStack>
            </Collapsible>

            <Collapsible label={t(V('sections.advanced.antigravity_title'))} defaultOpen={false}>
              <FieldStack>
                <SettingList>{renderSpecs([{ kind: 'toggle', key: 'quotaAntigravityCredits', label: V('sections.advanced.antigravity_credits') }], ctx)}</SettingList>
                <SettingList title={t(V('sections.system.antigravity_sensitive_words'))}>
                  {renderSpecs(
                    [{
                      kind: 'list',
                      key: 'antigravitySensitiveWords',
                      label: V('sections.system.antigravity_sensitive_words_label'),
                      desc: [V('sections.system.antigravity_sensitive_words_desc'), V('sections.system.antigravity_sensitive_words_hint')],
                      placeholderKey: V('sections.system.antigravity_sensitive_words_placeholder'),
                    }],
                    ctx,
                  )}
                </SettingList>
                <SensitiveReplacementList {...ctx} prefix="antigravity" />
                <SettingList title={t(V('sections.advanced.signature_title'))}>
                  {renderSpecs(
                    [
                      { kind: 'toggle', key: 'antigravitySignatureCacheEnabled', label: V('sections.system.antigravity_signature_cache'), desc: V('sections.system.antigravity_signature_cache_desc') },
                      { kind: 'toggle', key: 'antigravitySignatureBypassStrict', label: V('sections.system.antigravity_signature_strict'), desc: V('sections.system.antigravity_signature_strict_desc') },
                    ],
                    ctx,
                  )}
                </SettingList>
              </FieldStack>
            </Collapsible>

            <Collapsible label={t(V('sections.advanced.devin_title'))} defaultOpen={false}>
              <FieldStack>
                <SettingList title={t(V('sections.system.devin_sensitive_words'))} description={t(V('sections.system.devin_sensitive_words_desc'))}>
                  {renderSpecs(
                    [{
                      kind: 'list',
                      key: 'devinSensitiveWords',
                      label: V('sections.system.devin_sensitive_words_label'),
                      desc: V('sections.system.devin_sensitive_words_hint'),
                      keepDesc: true,
                      placeholderKey: V('sections.system.devin_sensitive_words_placeholder'),
                    }],
                    ctx,
                  )}
                </SettingList>
                <SensitiveReplacementList {...ctx} prefix="devin" />
              </FieldStack>
            </Collapsible>

            <Collapsible label={t(V('sections.headers.title'))} defaultOpen={false}>
              <FieldStack>
                <SettingList title={t(V('sections.headers.claude_title'))}>{renderSpecs(CLAUDE_HEADERS_SPECS, ctx)}</SettingList>
                <SettingList title={t(V('sections.headers.codex_title'))}>{renderSpecs(CODEX_HEADERS_SPECS, ctx)}</SettingList>
              </FieldStack>
            </Collapsible>
          </>
        );

      case 'payload':
        return <SectionPayloadBody {...ctx} />;
    }
  };

  return (
    <SectionCard
      indexLabel={indexLabel}
      icon={<Icon size={16} />}
      title={t(V(`sections.${section}.title`))}
      animateIn={animateIn}
      actions={section === 'advanced' ? headerAction : undefined}
    >
      {renderBody()}
    </SectionCard>
  );
}
