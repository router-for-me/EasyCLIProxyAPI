import { useEffect, useId, useState, type CSSProperties, type FormEvent } from 'react';
import { Minus, Plus } from 'lucide-react';
import { Button } from '../../components/Button';
import { useI18n } from '../../i18n';
import type { MessageKey } from '../../i18n/resources';
import {
  MAX_RANKING_SYNC_INTERVAL_SECONDS, MIN_RANKING_SYNC_INTERVAL_SECONDS, RANKING_INTERVAL_SLIDER_MAX,
  RANKING_INTERVAL_UNITS, RANKING_INTERVAL_UNIT_BOUNDS, RANKING_INTERVAL_UNIT_MULTIPLIER,
  normalizeRankingSyncIntervalSeconds, rankingIntervalToSliderPos, sliderPosToRankingInterval,
  splitRankingSyncInterval, type RankingSyncIntervalUnit,
} from '../../types/ranking';
import { formatIntervalText } from './rankingShared';

const QUICK_PRESETS: readonly number[] = [60, 120, 300, 900, 1800, 3600];
const SLIDER_TICKS: readonly number[] = [30, 300, 3600, 86_400];
const UNIT_LABELS: Readonly<Record<RankingSyncIntervalUnit, MessageKey>> = {
  seconds: 'ranking.schedule.unit_seconds', minutes: 'ranking.schedule.unit_minutes', hours: 'ranking.schedule.unit_hours',
};
const clamp = (v: number, min: number, max: number) => Math.max(min, Math.min(max, v));

export interface RankingIntervalEditorProps {
  savedSeconds: number; disabled?: boolean; testIdPrefix?: string; onApply: (seconds: number) => Promise<void> | void;
}

export function RankingIntervalEditor({
  savedSeconds: rawSavedSeconds, disabled = false, testIdPrefix = 'ranking-interval', onApply,
}: RankingIntervalEditorProps) {
  const { t } = useI18n();
  const inputId = useId();
  const savedSeconds = normalizeRankingSyncIntervalSeconds(rawSavedSeconds);
  const [unit, setUnit] = useState<RankingSyncIntervalUnit>(() => splitRankingSyncInterval(savedSeconds).unit);
  const [text, setText] = useState<string>(() => String(splitRankingSyncInterval(savedSeconds).value));

  const setFromSeconds = (secs: number) => {
    const next = splitRankingSyncInterval(secs);
    setUnit(next.unit); setText(String(next.value));
  };
  useEffect(() => { setFromSeconds(savedSeconds); }, [savedSeconds]);

  const bounds = RANKING_INTERVAL_UNIT_BOUNDS[unit];
  const trimmed = text.trim();
  const parsed = /^\d+$/.test(trimmed) ? Number.parseInt(trimmed, 10) : Number.NaN;
  const draftSeconds = Number.isInteger(parsed) ? parsed * RANKING_INTERVAL_UNIT_MULTIPLIER[unit] : null;
  const valid = draftSeconds !== null && draftSeconds >= MIN_RANKING_SYNC_INTERVAL_SECONDS && draftSeconds <= MAX_RANKING_SYNC_INTERVAL_SECONDS;
  const hasError = trimmed !== '' && !valid;
  const isDirty = valid && draftSeconds !== savedSeconds;
  const previewSecs = valid && draftSeconds !== null ? draftSeconds : savedSeconds;
  const previewText = formatIntervalText(t, previewSecs);
  const sliderPos = rankingIntervalToSliderPos(previewSecs);

  const handleUnit = (nextUnit: RankingSyncIntervalUnit) => {
    if (nextUnit === unit) return;
    const b = RANKING_INTERVAL_UNIT_BOUNDS[nextUnit];
    setUnit(nextUnit);
    setText(String(clamp(Math.round(previewSecs / RANKING_INTERVAL_UNIT_MULTIPLIER[nextUnit]), b.min, b.max)));
  };

  const handleStep = (dir: -1 | 1) => {
    const cur = Number.isInteger(parsed) ? parsed : clamp(Math.round(savedSeconds / RANKING_INTERVAL_UNIT_MULTIPLIER[unit]), bounds.min, bounds.max);
    setText(String(clamp(cur + dir * bounds.step, bounds.min, bounds.max)));
  };

  const handleSubmit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (isDirty && draftSeconds !== null && !disabled) void onApply(draftSeconds);
  };

  return (
    <form className="ranking-schedule-interval" onSubmit={handleSubmit}>
      <div className="ranking-schedule-interval-head">
        <label htmlFor={inputId} className="ranking-schedule-interval-label">{t('ranking.schedule.interval_label')}</label>
        <span className="ranking-schedule-interval-preview" data-dirty={isDirty ? 'true' : undefined} data-testid={`${testIdPrefix}-preview`}>
          {t('ranking.schedule.interval_badge', { interval: previewText })}
        </span>
      </div>
      <div className="ranking-interval-presets" role="group" aria-label={t('ranking.schedule.interval_label')}>
        {QUICK_PRESETS.map(secs => {
          const selected = savedSeconds === secs && !isDirty;
          return (
            <button key={secs} type="button" className="ranking-interval-preset-chip" aria-pressed={selected}
              data-selected={selected ? 'true' : undefined} disabled={disabled} data-testid={`${testIdPrefix}-preset-${secs}`}
              onClick={() => { if (!disabled) { setFromSeconds(secs); if (secs !== savedSeconds) void onApply(secs); } }}>
              {formatIntervalText(t, secs)}
            </button>
          );
        })}
      </div>
      <div className="ranking-interval-editor-row">
        <div className="ranking-interval-stepper" data-invalid={hasError ? 'true' : undefined}>
          <button type="button" className="ranking-interval-step-btn" disabled={disabled || (Number.isInteger(parsed) && parsed <= bounds.min)}
            aria-label={t('ranking.schedule.decrease_interval')} onClick={() => handleStep(-1)} data-testid={`${testIdPrefix}-step-down`}>
            <Minus size={13} aria-hidden="true" />
          </button>
          <input id={inputId} type="number" inputMode="numeric" min={bounds.min} max={bounds.max} step={1} value={text} disabled={disabled}
            aria-invalid={hasError || undefined} aria-label={t('ranking.schedule.interval_label')}
            onChange={e => setText(e.currentTarget.value)} data-testid={`${testIdPrefix}-input`} />
          <button type="button" className="ranking-interval-step-btn" disabled={disabled || (Number.isInteger(parsed) && parsed >= bounds.max)}
            aria-label={t('ranking.schedule.increase_interval')} onClick={() => handleStep(1)} data-testid={`${testIdPrefix}-step-up`}>
            <Plus size={13} aria-hidden="true" />
          </button>
        </div>
        <div className="ranking-interval-units" role="group" aria-label={t('ranking.schedule.interval_label')}>
          {RANKING_INTERVAL_UNITS.map(u => {
            const active = unit === u;
            return (
              <button key={u} type="button" className="ranking-interval-unit-btn" aria-pressed={active}
                data-selected={active ? 'true' : undefined} disabled={disabled} onClick={() => handleUnit(u)} data-testid={`${testIdPrefix}-unit-${u}`}>
                {t(UNIT_LABELS[u])}
              </button>
            );
          })}
        </div>
        <Button type="submit" size="sm" variant={isDirty ? 'primary' : 'secondary'} disabled={!isDirty || disabled}
          className="ranking-interval-apply-btn" data-testid={`${testIdPrefix}-apply`}>{t('ranking.schedule.apply_interval')}</Button>
      </div>
      <div className="ranking-interval-slider-wrap">
        <input type="range" className="ranking-interval-slider" min={0} max={RANKING_INTERVAL_SLIDER_MAX} step={1} value={sliderPos} disabled={disabled}
          aria-label={t('ranking.schedule.interval_label')} aria-valuetext={t('ranking.schedule.interval_badge', { interval: previewText })}
          style={{ '--ranking-slider-pct': `${(sliderPos / RANKING_INTERVAL_SLIDER_MAX) * 100}%` } as CSSProperties}
          onChange={e => setFromSeconds(sliderPosToRankingInterval(Number(e.currentTarget.value)))} data-testid={`${testIdPrefix}-slider`} />
        <div className="ranking-interval-ticks">
          {SLIDER_TICKS.map((secs, idx) => {
            const align = idx === 0 ? 'start' : idx === SLIDER_TICKS.length - 1 ? 'end' : 'center';
            const ratio = rankingIntervalToSliderPos(secs) / RANKING_INTERVAL_SLIDER_MAX;
            return (
              <button key={secs} type="button" className="ranking-interval-tick" disabled={disabled} data-align={align}
                data-active={previewSecs === secs ? 'true' : undefined}
                style={align === 'center' ? ({ '--ranking-tick-ratio': String(ratio) } as CSSProperties) : undefined}
                onClick={() => setFromSeconds(secs)}>{formatIntervalText(t, secs)}</button>
            );
          })}
        </div>
      </div>
      {hasError ? <p className="ranking-interval-error" role="alert">{t('ranking.schedule.interval_invalid')}</p> : null}
    </form>
  );
}
