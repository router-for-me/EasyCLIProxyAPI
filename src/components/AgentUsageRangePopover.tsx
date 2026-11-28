import { useId, useState, type FormEvent } from 'react';
import { useI18n } from '../i18n';
import {
  AGENT_USAGE_PRESETS,
  agentUsageDay,
  agentUsagePresetRange,
  type AgentUsageDateRange,
  type AgentUsagePreset,
} from '../services/agentUsage';
import { Popover } from './Popover';

export type AgentUsageCustomRange = AgentUsageDateRange & { preset?: AgentUsagePreset };

type AgentUsageRangePopoverProps = {
  anchor: HTMLElement;
  initial: AgentUsageDateRange | null;
  onApply: (range: AgentUsageCustomRange) => void;
  onClose: () => void;
};

export function AgentUsageRangePopover({ anchor, initial, onApply, onClose }: AgentUsageRangePopoverProps) {
  const { t } = useI18n();
  const presetsId = useId();
  const now = new Date();
  const today = agentUsageDay(now);
  const fallback = agentUsagePresetRange('thisWeek', now);
  const [start, setStart] = useState(initial?.start ?? fallback.start);
  const [end, setEnd] = useState(initial?.end ?? fallback.end);
  const reversed = Boolean(start && end && start > end);
  const valid = Boolean(start && end) && !reversed;

  const apply = (range: AgentUsageCustomRange) => {
    anchor.focus();
    onApply(range);
  };

  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (valid) apply({ start, end });
  };

  return (
    <Popover
      open
      as="form"
      anchor={anchor}
      onClose={onClose}
      onSubmit={submit}
      className="agent-usage-range-popover"
      ariaLabel={t('usage.agentUsage.customRange.title')}
      align="end"
      autoFocus
      dismissOnFocusOutside
    >
      <div className="agent-usage-range-presets" role="group" aria-labelledby={presetsId}>
        <span id={presetsId}>{t('usage.agentUsage.customRange.presets')}</span>
        {AGENT_USAGE_PRESETS.map((preset) => (
          <button key={preset} type="button" className="secondary-button small-button" data-preset={preset}
            onClick={() => apply({ ...agentUsagePresetRange(preset, new Date()), preset })}>
            {t(`usage.agentUsage.preset.${preset}`)}
          </button>
        ))}
      </div>
      <div className="agent-usage-range-fields">
        <label>
          <span>{t('usage.agentUsage.customRange.start')}</span>
          <input className="config-dialog-text-input" type="date" value={start} max={today} required
            aria-invalid={reversed} onChange={(event) => setStart(event.currentTarget.value)} />
        </label>
        <label>
          <span>{t('usage.agentUsage.customRange.end')}</span>
          <input className="config-dialog-text-input" type="date" value={end} max={today} required
            aria-invalid={reversed} onChange={(event) => setEnd(event.currentTarget.value)} />
        </label>
      </div>
      {reversed ? <p className="agent-usage-range-error">{t('usage.agentUsage.customRange.invalid')}</p> : null}
      <div className="agent-usage-range-actions">
        <button type="button" className="secondary-button small-button" onClick={() => {
          anchor.focus();
          onClose();
        }}>{t('common.cancel')}</button>
        <button type="submit" className="primary-button small-button" disabled={!valid}>{t('usage.agentUsage.customRange.apply')}</button>
      </div>
    </Popover>
  );
}
