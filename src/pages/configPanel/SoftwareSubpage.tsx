import { useEffect, useRef, useState } from 'react';
import { Bell, Clock3, EyeOff, Power, Settings2, Terminal, X } from 'lucide-react';
import { Select } from '../../components/Select';
import { FloatingNotice, useAppNotice } from '../../appNotice';
import { useSignInNotificationsPreference } from '../../components/useCredentialSignIn';
import { useI18n } from '../../i18n';
import { getSoftwareSettings, saveSoftwareSettings, type CloseBehavior, type SoftwareSettings } from '../../services/coreSettings';
import { onConfigFilesChanged } from '../../services/events';
import { useRuntimeCapabilities } from '../../services/platform';
import { settingsMessages } from '../../services/settingsNavigation';
import { templateText } from '../../i18n/templateConfig';
import { NativeSkeleton, SettingToggleRow } from './SettingsPrimitives';

type SoftwarePreferenceValues = Pick<
  SoftwareSettings,
  'closeBehavior' | 'autostartEnabled' | 'startCoreOnLaunch' | 'silentStartEnabled' | 'defaultTerminal'
>;

const DEFAULT_PREFS: SoftwarePreferenceValues = {
  closeBehavior: 'ask',
  autostartEnabled: false,
  startCoreOnLaunch: true,
  silentStartEnabled: false,
  defaultTerminal: 'auto',
};

const pickPrefs = (s: SoftwareSettings): SoftwarePreferenceValues => ({
  closeBehavior: s.closeBehavior,
  autostartEnabled: s.autostartEnabled,
  startCoreOnLaunch: s.startCoreOnLaunch,
  silentStartEnabled: s.silentStartEnabled,
  defaultTerminal: s.defaultTerminal,
});

const samePrefs = (a: SoftwarePreferenceValues, b: SoftwarePreferenceValues) =>
  a.closeBehavior === b.closeBehavior &&
  a.autostartEnabled === b.autostartEnabled &&
  a.startCoreOnLaunch === b.startCoreOnLaunch &&
  a.silentStartEnabled === b.silentStartEnabled &&
  a.defaultTerminal === b.defaultTerminal;

export function SoftwareSubpage({ title, external }: { title: string; external: boolean }) {
  const { t, locale } = useI18n();
  const capabilities = useRuntimeCapabilities();
  const feedback = useAppNotice();
  const [settings, setSettings] = useState<SoftwareSettings | null>(null);
  const [loading, setLoading] = useState(true);
  const [values, setValues] = useState<SoftwarePreferenceValues>(DEFAULT_PREFS);
  const [saving, setSaving] = useState(false);
  const [savedVisible, setSavedVisible] = useState(false);
  const [signInNotifications, setSignInNotifications] = useSignInNotificationsPreference();

  const mountedRef = useRef(true);
  const persistedRef = useRef<SoftwareSettings | null>(null);
  const desiredRef = useRef<SoftwarePreferenceValues | null>(null);
  const inFlightRef = useRef(false);
  const seqRef = useRef(0);
  const savedTimerRef = useRef<number | null>(null);
  const st = (k: keyof typeof settingsMessages) => templateText(settingsMessages[k], locale);

  const load = async (mode: 'replace' | 'preserve' = 'replace') => {
    const seqAtStart = seqRef.current;
    if (mode === 'replace') { setLoading(true); setSavedVisible(false); }
    try {
      const result = await getSoftwareSettings();
      if (!mountedRef.current) return;
      if (mode === 'preserve' && (inFlightRef.current || seqRef.current !== seqAtStart)) return;
      persistedRef.current = result;
      const next = pickPrefs(result);
      desiredRef.current = next;
      setSettings(result);
      setValues(next);
    } catch (error) {
      if (!mountedRef.current) return;
      if (mode === 'replace') { persistedRef.current = null; desiredRef.current = null; setSettings(null); }
      feedback.showNotice({ key: 'config.error.saveFailed', variables: { error: String(error) } }, 'error');
    } finally {
      if (mountedRef.current) setLoading(false);
    }
  };

  useEffect(() => {
    mountedRef.current = true;
    let disposed = false;
    let stop: (() => void) | null = null;
    void load('replace');
    void onConfigFilesChanged(() => { if (!disposed) void load('preserve'); }).then((unlisten) => {
      if (disposed) unlisten(); else stop = unlisten;
    });
    return () => {
      mountedRef.current = false;
      disposed = true;
      stop?.();
      if (savedTimerRef.current !== null) { window.clearTimeout(savedTimerRef.current); savedTimerRef.current = null; }
    };
  }, []);

  const flush = async () => {
    if (inFlightRef.current) return;
    inFlightRef.current = true;
    setSaving(true);
    let savedAny = false;
    try {
      while (desiredRef.current) {
        const target = desiredRef.current;
        const persisted = persistedRef.current;
        if (persisted && samePrefs(target, pickPrefs(persisted))) break;
        const result = await saveSoftwareSettings({ settings: target });
        persistedRef.current = result;
        savedAny = true;
        if (!mountedRef.current) return;
        setSettings(result);
        if (desiredRef.current === target) {
          const confirmed = pickPrefs(result);
          desiredRef.current = confirmed;
          setValues(confirmed);
          break;
        }
      }
      if (!mountedRef.current || !savedAny) return;
      setSavedVisible(true);
      if (savedTimerRef.current !== null) window.clearTimeout(savedTimerRef.current);
      savedTimerRef.current = window.setTimeout(() => {
        if (mountedRef.current) setSavedVisible(false);
        savedTimerRef.current = null;
      }, 2400);
    } catch (error) {
      if (!mountedRef.current) return;
      setSavedVisible(false);
      const seqAtFail = seqRef.current;
      if (persistedRef.current) {
        const rollback = pickPrefs(persistedRef.current);
        desiredRef.current = rollback;
        setValues(rollback);
      }
      feedback.showNotice({ key: 'config.error.saveFailed', variables: { error: String(error) } }, 'error');
      void getSoftwareSettings().then((latest) => {
        if (!mountedRef.current || inFlightRef.current || seqRef.current !== seqAtFail) return;
        persistedRef.current = latest;
        const synced = pickPrefs(latest);
        desiredRef.current = synced;
        setSettings(latest);
        setValues(synced);
      }).catch(() => {});
    } finally {
      inFlightRef.current = false;
      if (mountedRef.current) setSaving(false);
    }
  };

  const update = (patch: Partial<SoftwarePreferenceValues>) => {
    const persisted = persistedRef.current;
    if (!persisted) return;
    const base = desiredRef.current ?? pickPrefs(persisted);
    const next = { ...base, ...patch };
    if (samePrefs(base, next)) return;
    seqRef.current += 1;
    desiredRef.current = next;
    setValues(next);
    feedback.clearNotice();
    if (savedTimerRef.current !== null) { window.clearTimeout(savedTimerRef.current); savedTimerRef.current = null; }
    setSavedVisible(false);
    void flush();
  };

  const disabled = loading || settings === null;
  const rowClasses = { rowClass: 'config-software-setting-row', copyClass: 'config-software-setting-copy', iconClass: 'config-software-setting-icon' };

  return (
    <section id="config-native-software" tabIndex={-1} className="panel surface-card config-software-panel">
      <div className="config-panel-heading">
        <div className="config-heading-title"><Settings2 size={18} aria-hidden="true" /><h2>{title}</h2></div>
        <div className="config-heading-actions">
          {loading && settings === null ? <span className="config-inline-status">{t('common.loading')}</span>
            : settings === null ? <span className="state-pill">{t('common.unavailable')}</span>
            : saving ? <span className="state-pill">{t('common.saving')}</span>
            : savedVisible ? <span className="state-pill success">{t('config.network.saved')}</span>
            : <span className="config-inline-status">{st('automatic')}</span>}
        </div>
      </div>
      {loading && settings === null ? <NativeSkeleton /> : (
        <>
          <div className="config-software-content">
            <div className="config-software-settings-list">
              {capabilities.supportsAutostart && (
                <SettingToggleRow {...rowClasses} id="config-software-autostart" icon={<Clock3 size={17} />} title={t('config.software.autostart')} description={t('config.software.autostartDescription')} checked={values.autostartEnabled} disabled={disabled} onChange={(autostartEnabled) => update({ autostartEnabled })} />
              )}
              <SettingToggleRow {...rowClasses} id="config-software-start-core" icon={<Power size={17} />} title={t('config.software.startCoreOnLaunch')} description={external ? st('externalUnsupported') : t('config.software.startCoreOnLaunchDescription')} checked={values.startCoreOnLaunch} disabled={external || disabled} onChange={(startCoreOnLaunch) => update({ startCoreOnLaunch })} />
              {capabilities.supportsTray && (
                <>
                  <SettingToggleRow {...rowClasses} id="config-software-silent-start" icon={<EyeOff size={17} />} title={t('config.software.silentStart')} description={t('config.software.silentStartDescription')} checked={values.silentStartEnabled} disabled={disabled} onChange={(silentStartEnabled) => update({ silentStartEnabled })} />
                  <SettingToggleRow {...rowClasses} id="config-software-sign-in-notifications" icon={<Bell size={17} />} title={t('config.software.signInNotifications')} description={t('config.software.signInNotificationsDescription')} checked={signInNotifications} onChange={setSignInNotifications} />
                </>
              )}
              {capabilities.canLaunchDesktopApps && (
                <div className={`config-software-setting-row config-software-close-row${disabled ? ' is-disabled' : ''}`}>
                  <label className="config-software-setting-copy" htmlFor="config-software-default-terminal">
                    <span className="config-software-setting-icon" aria-hidden="true"><Terminal size={17} /></span>
                    <div><strong>{t('config.software.defaultTerminal')}</strong><small>{t('config.software.defaultTerminalDescription')}</small></div>
                  </label>
                  <div className="config-software-select">
                    <Select id="config-software-default-terminal" aria-label={t('config.software.defaultTerminal')} className="config-network-input" value={values.defaultTerminal} disabled={disabled} onChange={(e) => update({ defaultTerminal: e.currentTarget.value })}>
                      {(settings?.availableTerminals ?? []).map((term) => (
                        <option value={term.id} key={term.id}>{term.id === 'auto' ? t('config.software.terminal.auto') : term.label}</option>
                      ))}
                    </Select>
                  </div>
                </div>
              )}
              {capabilities.supportsTray && (
                <div className={`config-software-setting-row config-software-close-row${disabled ? ' is-disabled' : ''}`}>
                  <label className="config-software-setting-copy" htmlFor="config-software-close-behavior">
                    <span className="config-software-setting-icon" aria-hidden="true"><X size={17} /></span>
                    <div><strong>{t('config.software.closeBehavior')}</strong><small>{t('config.software.closeBehaviorDescription')}</small></div>
                  </label>
                  <div className="config-software-select">
                    <Select id="config-software-close-behavior" aria-label={t('config.software.closeBehavior')} className="config-network-input" value={values.closeBehavior} disabled={disabled} onChange={(e) => update({ closeBehavior: e.currentTarget.value as CloseBehavior })}>
                      <option value="ask">{t('config.software.behavior.ask')}</option>
                      <option value="minimize-to-tray">{t('config.software.behavior.minimize')}</option>
                      <option value="exit">{t('config.software.behavior.exit')}</option>
                    </Select>
                  </div>
                </div>
              )}
            </div>
          </div>
          <FloatingNotice key={feedback.revision} notice={feedback.notice} onDismiss={feedback.clearNotice} />
        </>
      )}
    </section>
  );
}
