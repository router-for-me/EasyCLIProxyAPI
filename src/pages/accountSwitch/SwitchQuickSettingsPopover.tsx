import { useRef, useState } from 'react';
import { SlidersHorizontal, X } from 'lucide-react';
import { Popover } from '../../components/Popover';
import { Switch } from '../../components/Switch';
import { useI18n } from '../../i18n';
import { readJsonStorage, writeJsonStorage } from '../../services/storage';
import type { AccountSummary, PlatformRuntimeStatus, SwitchAccountOptions, SwitchPlatformId } from '../../services/accountSwitch';
import { cx, isProxyMode, toggleListValue } from './AccountSwitchHelpers';
import { SyncTargetsChecklist } from './AccountSwitchParts';

const QUICK_SETTINGS_KEY = 'cpa-gui.account-switch.quick-settings.v1';

export interface PlatformSwitchPreferences {
  decoupleCpaProxy: boolean;
  refreshBeforeSwitch: boolean;
  syncTargets: string[] | null;
  restartClient: boolean;
  confirmBeforeSwitch: boolean;
}

export type QuickSettingsMap = Partial<Record<SwitchPlatformId | '__global__', PlatformSwitchPreferences>>;

export const DEFAULT_SWITCH_PREFERENCES: PlatformSwitchPreferences = {
  decoupleCpaProxy: true,
  refreshBeforeSwitch: true,
  syncTargets: null,
  restartClient: false,
  confirmBeforeSwitch: false,
};

export function loadQuickSettingsMap(): QuickSettingsMap {
  const parsed = readJsonStorage<unknown>(QUICK_SETTINGS_KEY, null);
  return parsed && typeof parsed === 'object' && !Array.isArray(parsed) ? (parsed as QuickSettingsMap) : {};
}

export const saveQuickSettingsMap = (map: QuickSettingsMap): void => {
  writeJsonStorage(QUICK_SETTINGS_KEY, map);
};

export const getPlatformSwitchPreferences = (map: QuickSettingsMap, platform: SwitchPlatformId | null): PlatformSwitchPreferences => ({
  ...DEFAULT_SWITCH_PREFERENCES,
  ...(map.__global__ ?? DEFAULT_SWITCH_PREFERENCES),
  ...(platform ? map[platform] : undefined),
});

export function resolveSwitchOptions(status: PlatformRuntimeStatus, account: AccountSummary, pref: PlatformSwitchPreferences): SwitchAccountOptions {
  const installedIds = status.syncTargets.filter((item) => item.installed).map((item) => item.id);
  const validIds = new Set(status.syncTargets.map((item) => item.id));
  return {
    decoupleCpaProxy: pref.decoupleCpaProxy && isProxyMode(status.proxy.mode),
    refreshBeforeSwitch: pref.refreshBeforeSwitch && account.hasRefreshToken,
    syncTargets: pref.syncTargets === null ? installedIds : pref.syncTargets.filter((id) => validIds.has(id)),
    restartClient: pref.restartClient && status.supportsClientRestart && status.running,
  };
}

type BoolPrefKey = 'decoupleCpaProxy' | 'refreshBeforeSwitch' | 'restartClient' | 'confirmBeforeSwitch';
const PRIMARY_TOGGLES: ReadonlyArray<readonly [BoolPrefKey, string, string]> = [
  ['decoupleCpaProxy', 'accountSwitch.quickSettings.decouple', 'accountSwitch.quickSettings.decoupleHint'],
  ['refreshBeforeSwitch', 'accountSwitch.quickSettings.refreshToken', 'accountSwitch.quickSettings.refreshTokenHint'],
  ['restartClient', 'accountSwitch.quickSettings.restartClient', 'accountSwitch.quickSettings.restartClientHint'],
];

export function SwitchQuickSettingsPopover({
  status, preferences, onUpdate,
}: {
  status?: PlatformRuntimeStatus;
  preferences: PlatformSwitchPreferences;
  onUpdate: (patch: Partial<PlatformSwitchPreferences>) => void;
}) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const activeSyncIds = status && preferences.syncTargets === null
    ? status.syncTargets.filter((item) => item.installed).map((item) => item.id)
    : preferences.syncTargets ?? [];

  const renderToggleRow = (key: BoolPrefKey, labelKey: string, hintKey: string) => {
    const label = t(labelKey);
    return (
      <div key={key} className="fd-qs-row">
        <div className="fd-qs-label"><strong>{label}</strong><small>{t(hintKey)}</small></div>
        <Switch checked={preferences[key]} onChange={(e) => onUpdate({ [key]: e.target.checked })} aria-label={label} />
      </div>
    );
  };

  return (
    <div className="fd-qs-wrap">
      <button
        ref={triggerRef}
        type="button"
        className={cx('fd-subtle-btn', open && 'is-accent')}
        aria-haspopup="dialog"
        aria-expanded={open}
        title={t('accountSwitch.quickSettings.button')}
        onClick={() => setOpen((prev) => !prev)}
      >
        <SlidersHorizontal size={13} aria-hidden="true" />
        <span>{t('accountSwitch.quickSettings.button')}</span>
      </button>

      <Popover
        open={open}
        onClose={() => setOpen(false)}
        anchor={triggerRef}
        className="fd-qs-popover fd-qs-popover-portal"
        ariaLabel={t('accountSwitch.quickSettings.title')}
        align="end"
        gap={8}
        edgeGap={16}
        width={356}
      >
        <div className="fd-qs-head">
          <div className="fd-qs-title">
            <strong>{status ? t('accountSwitch.quickSettings.platformTitle', { platform: status.displayName }) : t('accountSwitch.quickSettings.title')}</strong>
            <span>{t('accountSwitch.quickSettings.subtitle')}</span>
          </div>
          <button type="button" className="fd-card-icon" aria-label={t('common.close')} onClick={() => setOpen(false)}>
            <X size={14} aria-hidden="true" />
          </button>
        </div>
        <div className="fd-qs-body">
          {PRIMARY_TOGGLES.filter(([key]) => key !== 'restartClient' || !status || status.supportsClientRestart)
            .map(([key, labelKey, hintKey]) => renderToggleRow(key, labelKey, hintKey))}
          {status ? (
            <SyncTargetsChecklist
              targets={status.syncTargets}
              activeIds={activeSyncIds}
              onToggle={(id) => onUpdate({ syncTargets: toggleListValue(activeSyncIds, id) })}
              variant="popover"
              t={t}
            />
          ) : null}
          <div className="fd-qs-divider" />
          {renderToggleRow('confirmBeforeSwitch', 'accountSwitch.quickSettings.confirmSwitch', 'accountSwitch.quickSettings.confirmSwitchHint')}
        </div>
      </Popover>
    </div>
  );
}
