import type { ReactNode } from 'react';
import { ArrowRight, CalendarClock, Check, CheckCircle2, Copy, KeyRound, Link2, LoaderCircle, RotateCw } from 'lucide-react';
import type { AppLocale } from '../../i18n';
import { BrandIcon } from '../../components/BrandIcon';
import { Checkbox } from '../../components/Checkbox';
import type { AccountSummary, QuotaMetric, SwitchPlatformId, SyncTargetInfo } from '../../services/accountSwitch';
import {
  BRAND_ICON_KEY, cx, describeAccountExpiry, formatAbsoluteDateTime, formatResetCountdown,
  isMonoDarkIcon, localizeQuotaMetricDetail, localizeQuotaMetricLabel, quotaTone, tierBadgeVariant,
  type TranslateFn,
} from './AccountSwitchHelpers';

export const PlatformBrandSlot = ({ platform, size, className = 'fd-icon-slot' }: {
  platform: SwitchPlatformId; size: number; className?: string;
}) => (
  <span className={cx(className, isMonoDarkIcon(platform) && 'fd-mono-icon')}>
    <BrandIcon name={BRAND_ICON_KEY[platform]} size={size} />
  </span>
);

export const TierPill = ({ planType, xs = false }: { planType: string | null; xs?: boolean }) =>
  planType ? <span className={cx('fd-tier-pill', xs && 'is-xs', `tier-${tierBadgeVariant(planType)}`)}>{planType}</span> : null;

export const CopyMiniButton = ({ copied, onClick, t }: { copied: boolean; onClick: () => void; t: TranslateFn }) => (
  <button
    type="button"
    className={cx('fd-copy-mini', copied && 'is-copied')}
    title={t(copied ? 'accountSwitch.actions.copied' : 'accountSwitch.actions.copyEmail')}
    aria-label={t('accountSwitch.actions.copyEmail')}
    onClick={onClick}
  >
    {copied ? <Check size={12} /> : <Copy size={12} />}
  </button>
);

export const BusyButton = ({
  busy = false, disabled = false, icon, label, className = 'primary-button', type = 'button',
  spinnerSize = 14, autoFocus = false, onClick,
}: {
  busy?: boolean; disabled?: boolean; icon?: ReactNode; label: string; className?: string;
  type?: 'button' | 'submit'; spinnerSize?: number; autoFocus?: boolean; onClick?: () => void;
}) => (
  <button type={type} className={className} disabled={busy || disabled} autoFocus={autoFocus} onClick={onClick}>
    {busy ? <LoaderCircle size={spinnerSize} className="spin" aria-hidden="true" /> : icon}
    <span>{label}</span>
  </button>
);

export function SwitchCtaButton({
  isActive, isSwitching, disabled, activeIcon = 'dot', onSwitch, t,
}: {
  isActive: boolean; isSwitching: boolean; disabled: boolean;
  activeIcon?: 'dot' | 'check'; onSwitch: (shiftKey: boolean) => void; t: TranslateFn;
}) {
  if (isActive) {
    return (
      <span className="fd-active-label">
        {activeIcon === 'check' ? <CheckCircle2 size={13} aria-hidden="true" /> : <i className="fd-live-dot" aria-hidden="true" />}
        <span>{t('accountSwitch.actions.active')}</span>
      </span>
    );
  }
  return (
    <button
      type="button"
      className="fd-row-switch-btn"
      disabled={disabled}
      title={t('accountSwitch.actions.switchWithOptions')}
      onClick={(e) => onSwitch(e.shiftKey)}
    >
      {isSwitching ? <LoaderCircle size={12} className="spin" aria-hidden="true" /> : null}
      <span>{t(isSwitching ? 'accountSwitch.actions.switching' : 'accountSwitch.actions.switchShort')}</span>
      {!isSwitching ? <ArrowRight size={12} aria-hidden="true" /> : null}
    </button>
  );
}

export function QuotaMeterGrid({
  metrics, locale, t, variant = 'card', resetPrefix = '', emptyText,
}: {
  metrics: readonly QuotaMetric[]; locale: AppLocale; t: TranslateFn;
  variant?: 'card' | 'table'; resetPrefix?: string; emptyText?: string;
}) {
  if (metrics.length === 0) return <span className="fd-quota-muted">{emptyText ?? t('accountSwitch.card.noQuota')}</span>;
  return (
    <div className={variant === 'table' ? 'fd-table-meters' : 'fd-meter-grid'}>
      {metrics.map((metric) => {
        const pct = metric.remainingPercent;
        const tone = quotaTone(pct);
        const absReset = formatAbsoluteDateTime(metric.resetAt, locale, false);
        const title = absReset ? t('accountSwitch.quota.resetAtTooltip', { time: absReset }) : undefined;
        const label = localizeQuotaMetricLabel(metric, t);
        const pctText = pct !== null ? `${Math.round(pct)}%` : '—';
        const width = `${Math.max(0, Math.min(100, pct ?? 0))}%`;
        if (variant === 'table') {
          return (
            <div key={metric.id} className="fd-table-meter" title={title}>
              <span>{label}</span>
              <div className="fd-meter-track"><div className={`fd-meter-fill tone-${tone}`} style={{ width }} /></div>
              <strong className={`tone-${tone}`}>{pctText}</strong>
            </div>
          );
        }
        const detail = localizeQuotaMetricDetail(metric.detail, t);
        const reset = detail ? null : formatResetCountdown(metric.resetAt, t);
        const subText = detail ?? (reset ? `${resetPrefix}${reset}` : null);
        return (
          <div key={metric.id} className="fd-meter" title={title}>
            <div className="fd-meter-head">
              <span className="fd-meter-label">
                {label}
                {subText ? <small className="fd-meter-reset"> · {subText}</small> : null}
              </span>
              <strong className={`fd-meter-pct tone-${tone}`}>{pctText}</strong>
            </div>
            <div className="fd-meter-track"><div className={`fd-meter-fill tone-${tone}`} style={{ width }} /></div>
          </div>
        );
      })}
    </div>
  );
}

const ExpiryIcon = ({ kind, size }: { kind: 'plan' | 'token' | 'none'; size: number }) =>
  kind === 'plan' ? <CalendarClock size={size} aria-hidden="true" /> : <KeyRound size={size} aria-hidden="true" />;

export function AccountExpiryStack({
  account, locale, t, refreshing, onRefresh, hideWhenNone = false, dataAccountId,
}: {
  account: AccountSummary; locale: AppLocale; t: TranslateFn; refreshing: boolean;
  onRefresh: () => void; hideWhenNone?: boolean; dataAccountId?: string;
}) {
  const expiry = describeAccountExpiry(account, locale, t);
  if (hideWhenNone && expiry.kind === 'none' && !expiry.canManualRefreshToken) return null;
  const refreshBtn = (tip: string) => (
    <button type="button" className="fd-expiry-refresh-btn" disabled={refreshing} title={tip} onClick={onRefresh}>
      <RotateCw size={11} className={refreshing ? 'spin' : ''} aria-hidden="true" />
      <span>{t('accountSwitch.expiry.clickToRefresh')}</span>
    </button>
  );
  return (
    <div className="fd-card-expiry-stack">
      {!hideWhenNone || expiry.kind !== 'none' ? (
        <div className="fd-card-expiry-row">
          <div className={`fd-card-expiry tone-${expiry.tone}`} data-account-expiry={dataAccountId} title={expiry.tooltip}>
            <ExpiryIcon kind={expiry.kind} size={12} />
            <span>{expiry.label}</span>
          </div>
          {expiry.kind === 'token' && expiry.canManualRefreshToken ? refreshBtn(expiry.tooltip) : null}
        </div>
      ) : null}
      {expiry.kind === 'plan' && expiry.canManualRefreshToken ? (
        <div className="fd-card-expiry-row">
          <div className="fd-card-expiry tone-soon" title={t('accountSwitch.expiry.tokenExpiredAutoTooltip')}>
            <KeyRound size={12} aria-hidden="true" />
            <span>{t('accountSwitch.expiry.tokenExpiredAuto')}</span>
          </div>
          {refreshBtn(t('accountSwitch.expiry.tokenExpiredAutoTooltip'))}
        </div>
      ) : null}
    </div>
  );
}

export function AccountExpiryPill({
  account, locale, t, refreshing, onRefresh, showWhenNone = false,
}: {
  account: AccountSummary; locale: AppLocale; t: TranslateFn; refreshing: boolean;
  onRefresh: () => void; showWhenNone?: boolean;
}) {
  const expiry = describeAccountExpiry(account, locale, t);
  if (expiry.canManualRefreshToken) {
    return (
      <button type="button" className="fd-expiry-pill is-action tone-soon" disabled={refreshing} title={expiry.tooltip} onClick={onRefresh}>
        <RotateCw size={11} className={refreshing ? 'spin' : ''} aria-hidden="true" />
        <span>{t('accountSwitch.expiry.clickToRefresh')}</span>
      </button>
    );
  }
  if (!showWhenNone && expiry.kind === 'none') return null;
  return (
    <span className={`fd-expiry-pill tone-${expiry.tone}`} title={expiry.tooltip}>
      {expiry.kind !== 'none' ? <ExpiryIcon kind={expiry.kind} size={11} /> : null}
      <span>{expiry.compactLabel}</span>
    </span>
  );
}

export function CompactQuotaPills({
  account, locale, t, refreshing, onRefresh,
}: {
  account: AccountSummary; locale: AppLocale; t: TranslateFn; refreshing: boolean; onRefresh: () => void;
}) {
  return (
    <div className="fd-compact-quotas">
      <AccountExpiryPill account={account} locale={locale} t={t} refreshing={refreshing} onRefresh={onRefresh} />
      {(account.lastQuota?.metrics.slice(0, 2) ?? []).map((metric) => {
        const pct = metric.remainingPercent;
        return (
          <span key={metric.id} className={`fd-compact-pill tone-${quotaTone(pct)}`}>
            {localizeQuotaMetricLabel(metric, t)} {pct !== null ? `${Math.round(pct)}%` : '—'}
          </span>
        );
      })}
    </div>
  );
}

export function SyncTargetsChecklist({
  targets, activeIds, onToggle, variant, t,
}: {
  targets: readonly SyncTargetInfo[]; activeIds: readonly string[]; onToggle: (id: string) => void;
  variant: 'popover' | 'dialog'; t: TranslateFn;
}) {
  if (targets.length === 0) return null;
  const pop = variant === 'popover';
  return (
    <div className={pop ? 'fd-qs-sync' : 'as-sync-section'}>
      <div className={pop ? 'fd-qs-sync-head' : 'as-sync-heading'}>
        <Link2 size={pop ? 13 : 14} aria-hidden="true" />
        {pop ? <span>{t('accountSwitch.switchDialog.syncTitle')}</span> : <strong>{t('accountSwitch.switchDialog.syncTitle')}</strong>}
      </div>
      {!pop ? <p className="as-dialog-hint">{t('accountSwitch.switchDialog.syncHint')}</p> : null}
      <div className={pop ? 'fd-qs-sync-list' : 'as-sync-list'}>
        {targets.map((target) => (
          <label key={target.id} className={pop ? 'fd-qs-sync-item' : 'as-sync-item'}>
            <Checkbox className={pop ? 'fd-check' : undefined} checked={activeIds.includes(target.id)} onChange={() => onToggle(target.id)} />
            <span>{target.label}</span>
            <em className={target.installed ? 'installed' : ''}>
              {t(target.installed ? 'accountSwitch.status.installed' : 'accountSwitch.status.notInstalled')}
            </em>
          </label>
        ))}
      </div>
    </div>
  );
}

export const SwitchDialogActions = ({
  busy = false, onCancel, confirmLabel, confirmClass = 'primary-button', confirmType = 'button',
  confirmIcon, onConfirm, autoFocusConfirm = false, t,
}: {
  busy?: boolean; onCancel: () => void; confirmLabel: string; confirmClass?: string;
  confirmType?: 'button' | 'submit'; confirmIcon?: ReactNode; onConfirm?: () => void;
  autoFocusConfirm?: boolean; t: TranslateFn;
}) => (
  <>
    <button type="button" className="secondary-button" disabled={busy} onClick={onCancel}>{t('common.cancel')}</button>
    <BusyButton busy={busy} type={confirmType} className={confirmClass} icon={confirmIcon} label={confirmLabel} autoFocus={autoFocusConfirm} onClick={onConfirm} />
  </>
);
