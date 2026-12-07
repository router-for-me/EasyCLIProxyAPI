import { memo, useMemo, useState, type ReactNode } from 'react';
import { useTranslation } from '../../translation';
import { Button, Select } from '../../primitives';
import type {
  PayloadFilterRule,
  PayloadHeaderEntry,
  PayloadModelEntry,
  PayloadParamEntry,
  PayloadParamValueType,
  PayloadRule,
} from '../../visualConfig';
import { makeClientId } from '../../visualConfig';
import {
  getPayloadParamValidationError,
  VISUAL_CONFIG_PAYLOAD_VALUE_TYPE_OPTIONS,
} from '../../useVisualConfig';
import { FieldShell } from '../fields/FieldPrimitives';
import { ExpandableInput } from './ExpandableInput';
import { StringListEditor } from './StringListEditor';
import { buildProtocolOptions, getValidationMessage } from './shared';
import styles from './Blocks.module.scss';

const PR = (key: string) => `config_management.visual.payload_rules.${key}`;

function hasPayloadModelAdvancedSettings(model: PayloadModelEntry) {
  return Boolean(
    model.fromProtocol ||
      model.headers?.length ||
      model.match?.length ||
      model.notMatch?.length ||
      model.exist?.length ||
      model.notExist?.length,
  );
}

/** Shared typed parameter/condition list used by both PayloadRulesEditor and PayloadModelsEditor. */
function PayloadParamList({
  label,
  addLabel,
  pathPlaceholder,
  valueAriaLabel,
  entries,
  disabled,
  rawJsonValues = false,
  onChange,
}: {
  label: string;
  addLabel: string;
  pathPlaceholder: string;
  valueAriaLabel: string;
  entries: PayloadParamEntry[];
  disabled?: boolean;
  rawJsonValues?: boolean;
  onChange: (next: PayloadParamEntry[]) => void;
}) {
  const { t } = useTranslation();
  const valueTypeOptions = useMemo(
    () => VISUAL_CONFIG_PAYLOAD_VALUE_TYPE_OPTIONS.map((o) => ({ value: o.value, label: t(o.labelKey, { defaultValue: o.defaultLabel }) })),
    [t],
  );
  const booleanOptions = useMemo(
    () => [
      { value: 'true', label: t(PR('boolean_true')) },
      { value: 'false', label: t(PR('boolean_false')) },
    ],
    [t],
  );

  const update = (idx: number, patch: Partial<PayloadParamEntry>) =>
    onChange(entries.map((entry, i) => (i === idx ? { ...entry, ...patch } : entry)));

  const placeholderFor = (valueType: PayloadParamValueType) =>
    t(PR(valueType === 'string' || valueType === 'number' || valueType === 'boolean' || valueType === 'json' ? `value_${valueType}` : 'value_default'));

  return (
    <div className={styles.blockStack}>
      <div className={styles.blockLabel}>{label}</div>
      {entries.map((entry, idx) => {
        const error = getValidationMessage(
          t,
          getPayloadParamValidationError(rawJsonValues ? { ...entry, valueType: 'json' } : entry),
        );
        const lowerBool = entry.value.toLowerCase();
        return (
          <div key={entry.id} className={styles.payloadRuleParamGroup}>
            <div className={rawJsonValues ? `${styles.payloadRuleParamRow} ${styles.payloadRuleRawParamRow}` : styles.payloadRuleParamRow}>
              <ExpandableInput
                placeholder={pathPlaceholder}
                ariaLabel={pathPlaceholder}
                value={entry.path}
                onChange={(path) => update(idx, { path })}
                disabled={disabled}
              />
              {!rawJsonValues && (
                <Select
                  value={entry.valueType}
                  options={valueTypeOptions}
                  disabled={disabled}
                  ariaLabel={t(PR('param_type'))}
                  onChange={(nextValue) =>
                    update(idx, {
                      valueType: nextValue as PayloadParamValueType,
                      value: nextValue === 'boolean' ? 'true' : nextValue === 'json' && !entry.value.trim() ? '{}' : entry.value,
                    })
                  }
                />
              )}
              {rawJsonValues || entry.valueType === 'json' ? (
                <textarea
                  className={`input ${styles.payloadJsonInput}`}
                  placeholder={rawJsonValues ? t(PR('value_raw_json')) : placeholderFor(entry.valueType)}
                  aria-label={valueAriaLabel}
                  value={entry.value}
                  onChange={(e) => update(idx, rawJsonValues ? { value: e.target.value, valueType: 'json' } : { value: e.target.value })}
                  disabled={disabled}
                />
              ) : entry.valueType === 'boolean' ? (
                <Select
                  value={lowerBool === 'true' || lowerBool === 'false' ? lowerBool : ''}
                  options={booleanOptions}
                  placeholder={t(PR('value_boolean'))}
                  disabled={disabled}
                  ariaLabel={valueAriaLabel}
                  onChange={(value) => update(idx, { value })}
                />
              ) : (
                <ExpandableInput
                  placeholder={placeholderFor(entry.valueType)}
                  ariaLabel={valueAriaLabel}
                  value={entry.value}
                  onChange={(value) => update(idx, { value })}
                  disabled={disabled}
                />
              )}
              <Button variant="ghost" size="sm" className={styles.payloadRowActionButton} onClick={() => onChange(entries.filter((_, i) => i !== idx))} disabled={disabled}>
                {t('config_management.visual.common.delete')}
              </Button>
            </div>
            {error ? <div className={`error-box ${styles.payloadParamError}`}>{error}</div> : null}
          </div>
        );
      })}
      <div className={styles.actionRow}>
        <Button
          variant="secondary"
          size="sm"
          onClick={() => onChange([...entries, { id: makeClientId(), path: '', valueType: rawJsonValues ? 'json' : 'string', value: '' }])}
          disabled={disabled}
        >
          {addLabel}
        </Button>
      </div>
    </div>
  );
}

export const PayloadModelsEditor = memo(function PayloadModelsEditor({
  value,
  disabled,
  protocolFirst = false,
  onChange,
}: {
  value: PayloadModelEntry[];
  disabled?: boolean;
  protocolFirst?: boolean;
  onChange: (next: PayloadModelEntry[]) => void;
}) {
  const { t } = useTranslation();
  const protocolOptions = useMemo(() => buildProtocolOptions(t, [{ models: value }]), [value, t]);
  const fromProtocolOptions = useMemo(
    () => [
      { value: '', label: t(PR('provider_default')) },
      { value: 'openai', label: t(PR('provider_openai')) },
      { value: 'responses', label: t(PR('provider_responses')) },
      { value: 'gemini', label: t(PR('provider_gemini')) },
      { value: 'claude', label: t(PR('provider_claude')) },
    ],
    [t],
  );
  const [advancedOverrides, setAdvancedOverrides] = useState<Record<string, boolean>>({});
  const updateModel = (idx: number, patch: Partial<PayloadModelEntry>) =>
    onChange(value.map((m, i) => (i === idx ? { ...m, ...patch } : m)));
  const updateHeader = (mIdx: number, hIdx: number, patch: Partial<PayloadHeaderEntry>) =>
    updateModel(mIdx, { headers: (value[mIdx].headers ?? []).map((h, i) => (i === hIdx ? { ...h, ...patch } : h)) });

  return (
    <div className={styles.blockStack}>
      <div className={styles.blockLabel}>{t(PR('models'))}</div>
      {value.map((model, idx) => {
        const hasAdvanced = hasPayloadModelAdvancedSettings(model);
        const expanded = advancedOverrides[model.id] ?? hasAdvanced;
        const nameInput = (
          <ExpandableInput
            placeholder={t(PR('model_name'))}
            ariaLabel={t(PR('model_name'))}
            value={model.name}
            onChange={(name) => updateModel(idx, { name })}
            disabled={disabled}
          />
        );
        const protocolSelect = (
          <Select
            value={model.protocol ?? ''}
            options={protocolOptions}
            disabled={disabled}
            ariaLabel={t(PR('provider_type'))}
            onChange={(next) => updateModel(idx, { protocol: (next || undefined) as PayloadModelEntry['protocol'] })}
          />
        );
        return (
          <div key={model.id} className={styles.payloadModelGroup}>
            <div className={protocolFirst ? `${styles.payloadRuleModelRow} ${styles.payloadRuleModelRowProtocolFirst}` : styles.payloadRuleModelRow}>
              {protocolFirst ? <>{protocolSelect}{nameInput}</> : <>{nameInput}{protocolSelect}</>}
              <Button
                variant="secondary"
                size="sm"
                className={styles.payloadRowActionButton}
                onClick={() => setAdvancedOverrides((cur) => ({ ...cur, [model.id]: !(cur[model.id] ?? hasAdvanced) }))}
                disabled={disabled}
              >
                {expanded ? t(PR('hide_advanced')) : t(PR('advanced'))}
              </Button>
              <Button variant="ghost" size="sm" className={styles.payloadRowActionButton} onClick={() => onChange(value.filter((_, i) => i !== idx))} disabled={disabled}>
                {t('config_management.visual.common.delete')}
              </Button>
            </div>
            {expanded ? (
              <div className={styles.payloadModelAdvanced}>
                <div className={styles.payloadAdvancedGrid}>
                  <FieldShell label={t(PR('from_protocol'))}>
                    <Select
                      value={model.fromProtocol ?? ''}
                      options={fromProtocolOptions}
                      disabled={disabled}
                      ariaLabel={t(PR('from_protocol'))}
                      onChange={(next) => updateModel(idx, { fromProtocol: (next || undefined) as PayloadModelEntry['fromProtocol'] })}
                    />
                  </FieldShell>
                </div>
                <div className={styles.blockStack}>
                  <div className={styles.blockLabel}>{t(PR('headers'))}</div>
                  {(model.headers ?? []).map((header, hIdx) => (
                    <div key={header.id} className={styles.payloadHeaderRow}>
                      <ExpandableInput placeholder={t(PR('header_name'))} ariaLabel={t(PR('header_name'))} value={header.name} onChange={(name) => updateHeader(idx, hIdx, { name })} disabled={disabled} />
                      <ExpandableInput placeholder={t(PR('header_value'))} ariaLabel={t(PR('header_value'))} value={header.value} onChange={(val) => updateHeader(idx, hIdx, { value: val })} disabled={disabled} />
                      <Button variant="ghost" size="sm" className={styles.payloadRowActionButton} onClick={() => updateModel(idx, { headers: (model.headers ?? []).filter((_, i) => i !== hIdx) })} disabled={disabled}>
                        {t('config_management.visual.common.delete')}
                      </Button>
                    </div>
                  ))}
                  <div className={styles.actionRow}>
                    <Button variant="secondary" size="sm" onClick={() => updateModel(idx, { headers: [...(model.headers ?? []), { id: makeClientId(), name: '', value: '' }] })} disabled={disabled}>
                      {t(PR('add_header'))}
                    </Button>
                  </div>
                </div>
                {(['match', 'notMatch'] as const).map((key) => (
                  <PayloadParamList
                    key={key}
                    label={t(PR(key))}
                    addLabel={t(PR('add_condition'))}
                    pathPlaceholder={t(PR('condition_path'))}
                    valueAriaLabel={t(PR('condition_value'))}
                    entries={model[key] ?? []}
                    disabled={disabled}
                    onChange={(next) => updateModel(idx, { [key]: next })}
                  />
                ))}
                <div className={styles.payloadAdvancedGrid}>
                  {(['exist', 'notExist'] as const).map((key) => (
                    <div key={key} className={styles.blockStack}>
                      <div className={styles.blockLabel}>{t(PR(key))}</div>
                      <StringListEditor value={model[key] ?? []} disabled={disabled} placeholder={t(PR('condition_path'))} inputAriaLabel={t(PR('condition_path'))} onChange={(next) => updateModel(idx, { [key]: next })} />
                    </div>
                  ))}
                </div>
              </div>
            ) : null}
          </div>
        );
      })}
      <div className={styles.actionRow}>
        <Button variant="secondary" size="sm" onClick={() => onChange([...value, { id: makeClientId(), name: '', protocol: undefined }])} disabled={disabled}>
          {t(PR('add_model'))}
        </Button>
      </div>
    </div>
  );
});

function PayloadRuleListShell<T extends { id: string }>({
  rules,
  disabled,
  onAdd,
  onRemove,
  renderRule,
}: {
  rules: T[];
  disabled?: boolean;
  onAdd: () => void;
  onRemove: (idx: number) => void;
  renderRule: (rule: T, idx: number) => ReactNode;
}) {
  const { t } = useTranslation();
  return (
    <div className={styles.blockStack}>
      {rules.map((rule, idx) => (
        <div key={rule.id} className={styles.ruleCard}>
          <div className={styles.ruleCardHeader}>
            <div className={styles.ruleCardTitle}>{t(PR('rule'))} {idx + 1}</div>
            <Button variant="ghost" size="sm" onClick={() => onRemove(idx)} disabled={disabled}>
              {t('config_management.visual.common.delete')}
            </Button>
          </div>
          {renderRule(rule, idx)}
        </div>
      ))}
      {rules.length === 0 && <div className={styles.emptyState}>{t(PR('no_rules'))}</div>}
      <div className={styles.actionRow}>
        <Button variant="secondary" size="sm" onClick={onAdd} disabled={disabled}>
          {t(PR('add_rule'))}
        </Button>
      </div>
    </div>
  );
}

export const PayloadRulesEditor = memo(function PayloadRulesEditor({
  value,
  disabled,
  protocolFirst = false,
  rawJsonValues = false,
  onChange,
}: {
  value: PayloadRule[];
  disabled?: boolean;
  protocolFirst?: boolean;
  rawJsonValues?: boolean;
  onChange: (next: PayloadRule[]) => void;
}) {
  const { t } = useTranslation();
  const updateRule = (idx: number, patch: Partial<PayloadRule>) =>
    onChange(value.map((r, i) => (i === idx ? { ...r, ...patch } : r)));

  return (
    <PayloadRuleListShell
      rules={value}
      disabled={disabled}
      onAdd={() => onChange([...value, { id: makeClientId(), models: [], params: [] }])}
      onRemove={(idx) => onChange(value.filter((_, i) => i !== idx))}
      renderRule={(rule, idx) => (
        <>
          <PayloadModelsEditor value={rule.models} disabled={disabled} protocolFirst={protocolFirst} onChange={(models) => updateRule(idx, { models })} />
          <PayloadParamList
            label={t(PR('params'))}
            addLabel={t(PR('add_param'))}
            pathPlaceholder={t(PR('json_path'))}
            valueAriaLabel={t(PR('param_value'))}
            entries={rule.params}
            disabled={disabled}
            rawJsonValues={rawJsonValues}
            onChange={(params) => updateRule(idx, { params })}
          />
        </>
      )}
    />
  );
});

export const PayloadFilterRulesEditor = memo(function PayloadFilterRulesEditor({
  value,
  disabled,
  onChange,
}: {
  value: PayloadFilterRule[];
  disabled?: boolean;
  onChange: (next: PayloadFilterRule[]) => void;
}) {
  const { t } = useTranslation();
  const protocolOptions = useMemo(() => buildProtocolOptions(t, value), [value, t]);
  const updateRule = (idx: number, patch: Partial<PayloadFilterRule>) =>
    onChange(value.map((r, i) => (i === idx ? { ...r, ...patch } : r)));
  const updateModel = (rIdx: number, mIdx: number, patch: Partial<PayloadModelEntry>) =>
    updateRule(rIdx, { models: value[rIdx].models.map((m, i) => (i === mIdx ? { ...m, ...patch } : m)) });

  return (
    <PayloadRuleListShell
      rules={value}
      disabled={disabled}
      onAdd={() => onChange([...value, { id: makeClientId(), models: [], params: [] }])}
      onRemove={(idx) => onChange(value.filter((_, i) => i !== idx))}
      renderRule={(rule, rIdx) => (
        <>
          <div className={styles.blockStack}>
            <div className={styles.blockLabel}>{t(PR('models'))}</div>
            {rule.models.map((model, mIdx) => (
              <div key={model.id} className={styles.payloadFilterModelRow}>
                <ExpandableInput placeholder={t(PR('model_name'))} ariaLabel={t(PR('model_name'))} value={model.name} onChange={(name) => updateModel(rIdx, mIdx, { name })} disabled={disabled} />
                <Select value={model.protocol ?? ''} options={protocolOptions} disabled={disabled} ariaLabel={t(PR('provider_type'))} onChange={(next) => updateModel(rIdx, mIdx, { protocol: (next || undefined) as PayloadModelEntry['protocol'] })} />
                <Button variant="ghost" size="sm" className={styles.payloadRowActionButton} onClick={() => updateRule(rIdx, { models: rule.models.filter((_, i) => i !== mIdx) })} disabled={disabled}>
                  {t('config_management.visual.common.delete')}
                </Button>
              </div>
            ))}
            <div className={styles.actionRow}>
              <Button variant="secondary" size="sm" onClick={() => updateRule(rIdx, { models: [...rule.models, { id: makeClientId(), name: '', protocol: undefined }] })} disabled={disabled}>
                {t(PR('add_model'))}
              </Button>
            </div>
          </div>
          <div className={styles.blockStack}>
            <div className={styles.blockLabel}>{t(PR('remove_params'))}</div>
            <StringListEditor value={rule.params} disabled={disabled} placeholder={t(PR('json_path_filter'))} inputAriaLabel={t(PR('json_path_filter'))} onChange={(params) => updateRule(rIdx, { params })} />
          </div>
        </>
      )}
    />
  );
});
