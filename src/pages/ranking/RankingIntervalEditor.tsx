import { useEffect, useId, useState, type CSSProperties, type FormEvent } from 'react';
import { Minus, Plus } from 'lucide-react';
import { Button } from '../../components/Button';
import { useI18n } from '../../i18n';
import type { MessageKey } from '../../i18n/resources';
import {
  MAX_RANKING_SYNC_INTERVAL_SECONDS,
  MIN_RANKING_SYNC_INTERVAL_SECONDS,
  RANKING_INTERVAL_SLIDER_MAX,
  RANKING_INTERVAL_UNITS,
  RANKING_INTERVAL_UNIT_BOUNDS,
  RANKING_INTERVAL_UNIT_MULTIPLIER,
  describeRankingSyncInterval,
  normalizeRankingSyncIntervalSeconds,
  rankingIntervalToSliderPos,
  sliderPosToRankingInterval,
  splitRankingSyncInterval,
  type RankingSyncIntervalUnit,
} from '../../types/ranking';

const QUICK_INTERVAL_PRESETS: readonly number[] = [60, 120, 300, 900, 1800, 3600];
const SLIDER_TICKS: readonly number[] = [30, 300, 3600, 86_400];

const UNIT_LABEL_KEYS: Readonly<Record<RankingSyncIntervalUnit, MessageKey>> = {
  seconds: 'ranking.schedule.unit_seconds',
  minutes: 'ranking.schedule.unit_minutes',
  hours: 'ranking.schedule.unit_hours',
};

export interface RankingIntervalEditorProps {
  savedSeconds: number;
  disabled?: boolean;
  testIdPrefix?: string;
  onApply: (seconds: number) => Promise<void> | void;
}

export function RankingIntervalEditor({
  savedSeconds: rawSavedSeconds,
  disabled = false,
  testIdPrefix = 'ranking-interval',
  onApply,
}: RankingIntervalEditorProps) {
  const { t } = useI18n();
  const intervalInputId = useId();
  const savedIntervalSeconds = normalizeRankingSyncIntervalSeconds(rawSavedSeconds);
  const initialSplit = splitRankingSyncInterval(savedIntervalSeconds);
  const [intervalUnit, setIntervalUnit] = useState<RankingSyncIntervalUnit>(initialSplit.unit);
  const [intervalText, setIntervalText] = useState<string>(String(initialSplit.value));

  useEffect(() => {
    const next = splitRankingSyncInterval(savedIntervalSeconds);
    setIntervalUnit(next.unit);
    setIntervalText(String(next.value));
  }, [savedIntervalSeconds]);

  const formatInterval = (seconds: number) => {
    const desc = describeRankingSyncInterval(seconds);
    return t(desc.key as MessageKey, desc.params);
  };

  const bounds = RANKING_INTERVAL_UNIT_BOUNDS[intervalUnit];
  const trimmedText = intervalText.trim();
  const parsedValue = /^\d+$/.test(trimmedText) ? Number.parseInt(trimmedText, 10) : Number.NaN;
  const draftSeconds = Number.isInteger(parsedValue)
    ? parsedValue * RANKING_INTERVAL_UNIT_MULTIPLIER[intervalUnit]
    : null;
  const isDraftValid = draftSeconds !== null
    && draftSeconds >= MIN_RANKING_SYNC_INTERVAL_SECONDS
    && draftSeconds <= MAX_RANKING_SYNC_INTERVAL_SECONDS;
  const hasDraftError = trimmedText !== '' && !isDraftValid;
  const isDirty = isDraftValid && draftSeconds !== savedIntervalSeconds;
  const activePreviewSeconds = isDraftValid && draftSeconds !== null ? draftSeconds : savedIntervalSeconds;
  const activePreviewText = formatInterval(activePreviewSeconds);
  const sliderPos = rankingIntervalToSliderPos(activePreviewSeconds);
  const sliderPercent = (sliderPos / RANKING_INTERVAL_SLIDER_MAX) * 100;
  const canStepDown = Number.isInteger(parsedValue) ? parsedValue > bounds.min : true;
  const canStepUp = Number.isInteger(parsedValue) ? parsedValue < bounds.max : true;

  const setDraftFromSeconds = (seconds: number) => {
    const next = splitRankingSyncInterval(seconds);
    setIntervalUnit(next.unit);
    setIntervalText(String(next.value));
  };

  const handleUnitChange = (nextUnit: RankingSyncIntervalUnit) => {
    if (nextUnit === intervalUnit) return;
    const nextBounds = RANKING_INTERVAL_UNIT_BOUNDS[nextUnit];
    const converted = Math.round(activePreviewSeconds / RANKING_INTERVAL_UNIT_MULTIPLIER[nextUnit]);
    const clamped = Math.max(nextBounds.min, Math.min(nextBounds.max, converted));
    setIntervalUnit(nextUnit);
    setIntervalText(String(clamped));
  };

  const handleStep = (direction: -1 | 1) => {
    const fallback = Math.max(
      bounds.min,
      Math.min(bounds.max, Math.round(savedIntervalSeconds / RANKING_INTERVAL_UNIT_MULTIPLIER[intervalUnit])),
    );
    const current = Number.isInteger(parsedValue) ? parsedValue : fallback;
    const next = Math.max(bounds.min, Math.min(bounds.max, current + direction * bounds.step));
    setIntervalText(String(next));
  };

  const handlePresetClick = (presetSeconds: number) => {
    if (disabled) return;
    setDraftFromSeconds(presetSeconds);
    if (presetSeconds !== savedIntervalSeconds) {
      void onApply(presetSeconds);
    }
  };

  const handleApplyInterval = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!isDirty || draftSeconds === null || disabled) return;
    void onApply(draftSeconds);
  };

  return (
    <form className="ranking-schedule-interval" onSubmit={handleApplyInterval}>
      <div className="ranking-schedule-interval-head">
        <label htmlFor={intervalInputId} className="ranking-schedule-interval-label">
          {t('ranking.schedule.interval_label')}
        </label>
        <span
          className="ranking-schedule-interval-preview"
          data-dirty={isDirty ? 'true' : undefined}
          data-testid={`${testIdPrefix}-preview`}
        >
          {t('ranking.schedule.interval_badge', { interval: activePreviewText })}
        </span>
      </div>

      <div
        className="ranking-interval-presets"
        role="group"
        aria-label={t('ranking.schedule.interval_label')}
      >
        {QUICK_INTERVAL_PRESETS.map((presetSecs) => {
          const selected = savedIntervalSeconds === presetSecs && !isDirty;
          return (
            <button
              key={presetSecs}
              type="button"
              className="ranking-interval-preset-chip"
              aria-pressed={selected}
              data-selected={selected ? 'true' : undefined}
              disabled={disabled}
              onClick={() => handlePresetClick(presetSecs)}
              data-testid={`${testIdPrefix}-preset-${presetSecs}`}
            >
              {formatInterval(presetSecs)}
            </button>
          );
        })}
      </div>

      <div className="ranking-interval-editor-row">
        <div
          className="ranking-interval-stepper"
          data-invalid={hasDraftError ? 'true' : undefined}
        >
          <button
            type="button"
            className="ranking-interval-step-btn"
            disabled={disabled || !canStepDown}
            aria-label={t('ranking.schedule.decrease_interval')}
            onClick={() => handleStep(-1)}
            data-testid={`${testIdPrefix}-step-down`}
          >
            <Minus size={13} aria-hidden="true" />
          </button>
          <input
            id={intervalInputId}
            type="number"
            inputMode="numeric"
            min={bounds.min}
            max={bounds.max}
            step={1}
            value={intervalText}
            disabled={disabled}
            aria-invalid={hasDraftError || undefined}
            aria-label={t('ranking.schedule.interval_label')}
            onChange={(event) => setIntervalText(event.currentTarget.value)}
            data-testid={`${testIdPrefix}-input`}
          />
          <button
            type="button"
            className="ranking-interval-step-btn"
            disabled={disabled || !canStepUp}
            aria-label={t('ranking.schedule.increase_interval')}
            onClick={() => handleStep(1)}
            data-testid={`${testIdPrefix}-step-up`}
          >
            <Plus size={13} aria-hidden="true" />
          </button>
        </div>

        <div
          className="ranking-interval-units"
          role="group"
          aria-label={t('ranking.schedule.interval_label')}
        >
          {RANKING_INTERVAL_UNITS.map((unitItem) => {
            const active = intervalUnit === unitItem;
            return (
              <button
                key={unitItem}
                type="button"
                className="ranking-interval-unit-btn"
                aria-pressed={active}
                data-selected={active ? 'true' : undefined}
                disabled={disabled}
                onClick={() => handleUnitChange(unitItem)}
                data-testid={`${testIdPrefix}-unit-${unitItem}`}
              >
                {t(UNIT_LABEL_KEYS[unitItem])}
              </button>
            );
          })}
        </div>

        <Button
          type="submit"
          size="sm"
          variant={isDirty ? 'primary' : 'secondary'}
          disabled={!isDirty || disabled}
          className="ranking-interval-apply-btn"
          data-testid={`${testIdPrefix}-apply`}
        >
          {t('ranking.schedule.apply_interval')}
        </Button>
      </div>

      <div className="ranking-interval-slider-wrap">
        <input
          type="range"
          className="ranking-interval-slider"
          min={0}
          max={RANKING_INTERVAL_SLIDER_MAX}
          step={1}
          value={sliderPos}
          disabled={disabled}
          aria-label={t('ranking.schedule.interval_label')}
          aria-valuetext={t('ranking.schedule.interval_badge', { interval: activePreviewText })}
          style={{ '--ranking-slider-pct': `${sliderPercent}%` } as CSSProperties}
          onChange={(event) => {
            const secs = sliderPosToRankingInterval(Number(event.currentTarget.value));
            setDraftFromSeconds(secs);
          }}
          data-testid={`${testIdPrefix}-slider`}
        />
        <div className="ranking-interval-ticks">
          {SLIDER_TICKS.map((tickSecs, index) => {
            const align =
              index === 0 ? 'start' : index === SLIDER_TICKS.length - 1 ? 'end' : 'center';
            const ratio = rankingIntervalToSliderPos(tickSecs) / RANKING_INTERVAL_SLIDER_MAX;
            return (
              <button
                key={tickSecs}
                type="button"
                className="ranking-interval-tick"
                disabled={disabled}
                data-align={align}
                data-active={activePreviewSeconds === tickSecs ? 'true' : undefined}
                style={
                  align === 'center'
                    ? ({ '--ranking-tick-ratio': String(ratio) } as CSSProperties)
                    : undefined
                }
                onClick={() => setDraftFromSeconds(tickSecs)}
              >
                {formatInterval(tickSecs)}
              </button>
            );
          })}
        </div>
      </div>

      {hasDraftError ? (
        <p className="ranking-interval-error" role="alert">
          {t('ranking.schedule.interval_invalid')}
        </p>
      ) : null}
    </form>
  );
}
