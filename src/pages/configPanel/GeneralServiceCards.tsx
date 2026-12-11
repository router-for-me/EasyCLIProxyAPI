import { FormEvent, useEffect, useRef, useState } from 'react';
import { AlertCircle, Check, Copy, ExternalLink, Eye, EyeOff, KeyRound, Link2, Network } from 'lucide-react';
import { Notice } from '../../components/Notice';
import { SettingsHelp } from '../../components/SettingsHelp';
import { Switch } from '../../components/Switch';
import { FloatingNotice, useAppNotice } from '../../appNotice';
import { useI18n } from '../../i18n';
import { templateMessages, templateText } from '../../i18n/templateConfig';
import { openExternalUrl } from '../../services/appSettings';
import { copyTextToClipboard } from '../../services/clipboard';
import { formatListenAddress, webUiManagementUrl } from '../../services/clientAccess';
import { getCoreManagementSecretKey, type CoreConfigSettings, type CoreTlsSettings } from '../../services/coreSettings';
import { webAuth, type WebUiNetworkSettings } from '../../services/platform';
import { settingsMessages } from '../../services/settingsNavigation';
import { GITHUB_TOKEN_CREATE_URL } from '../configManagement/components/blocks/GitHubTokenField';
import { DirtyActions, NativeSkeleton, SecretInput } from './SettingsPrimitives';

function buildRandomManagementSecret(): string {
  const bytes = new Uint8Array(24);
  crypto.getRandomValues(bytes);
  return `webui-${Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('')}`;
}

function CoreManagementKeyRow({
  settings,
  pending,
  disabled,
  onSave,
}: {
  settings: CoreConfigSettings | null;
  pending: boolean;
  disabled: boolean;
  onSave: (secretKey: string) => Promise<void>;
}) {
  const { t, locale } = useI18n();
  const st = (k: keyof typeof settingsMessages) => templateText(settingsMessages[k], locale);
  const feedback = useAppNotice();
  const [open, setOpen] = useState(false);
  const [nextKey, setNextKey] = useState('');
  const [confirmKey, setConfirmKey] = useState('');
  const [showInput, setShowInput] = useState(false);
  const [error, setError] = useState('');
  const [saving, setSaving] = useState(false);
  const [revealedSecret, setRevealedSecret] = useState<string | null>(null);
  const [revealing, setRevealing] = useState(false);
  const [copied, setCopied] = useState(false);
  const copyTimerRef = useRef<number | null>(null);

  useEffect(() => () => { if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current); }, []);
  useEffect(() => { setRevealedSecret(null); }, [settings?.managementSecretConfigured, settings?.managementSecretMasked]);

  const configured = settings?.managementSecretConfigured === true;
  const readable = configured && settings?.managementSecretReadable === true;
  const controlsDisabled = disabled || saving || settings === null;

  const discard = () => {
    setNextKey('');
    setConfirmKey('');
    setShowInput(false);
    setError('');
    setOpen(false);
  };

  const generateKey = () => {
    const secret = buildRandomManagementSecret();
    setNextKey(secret);
    setConfirmKey(secret);
    setShowInput(true);
    setError('');
  };

  const toggleReveal = async () => {
    feedback.clearNotice();
    if (revealedSecret !== null) { setRevealedSecret(null); return; }
    if (revealing || controlsDisabled) return;
    setRevealing(true);
    try {
      const secret = await getCoreManagementSecretKey();
      if (secret) setRevealedSecret(secret);
      else feedback.showNotice({ key: 'ui.config.webuiKey.revealFailed' }, 'error');
    } catch {
      feedback.showNotice({ key: 'ui.config.webuiKey.revealFailed' }, 'error');
    } finally {
      setRevealing(false);
    }
  };

  const copyCurrentKey = async () => {
    feedback.clearNotice();
    if (controlsDisabled) return;
    try {
      const secret = revealedSecret ?? await getCoreManagementSecretKey();
      if (!secret) {
        feedback.showNotice({ key: 'ui.config.webuiKey.revealFailed' }, 'error');
        return;
      }
      await copyTextToClipboard(secret);
      setCopied(true);
      if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
      copyTimerRef.current = window.setTimeout(() => setCopied(false), 1800);
      feedback.showNotice({ key: 'ui.config.webuiKey.copied' }, 'success');
    } catch {
      feedback.showNotice({ key: 'ui.config.webuiKey.revealFailed' }, 'error');
    }
  };

  const regenerateLegacy = async () => {
    if (controlsDisabled) return;
    feedback.clearNotice();
    setSaving(true);
    try {
      await onSave(buildRandomManagementSecret());
      discard();
      setRevealedSecret(null);
      feedback.showNotice(t('config.webuiKey.notice.updated'), 'success');
    } catch (err) {
      feedback.showNotice({ key: 'config.error.saveFailed', variables: { error: err instanceof Error ? err.message : String(err) } }, 'error');
    } finally {
      setSaving(false);
    }
  };

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (controlsDisabled) return;
    feedback.clearNotice();
    setError('');
    const trimmed = nextKey.trim();
    const confirmed = confirmKey.trim();
    if (!trimmed) { setError(t('config.webuiKey.error.empty')); return; }
    if (trimmed.length > 512) { setError(t('config.webuiKey.error.tooLong')); return; }
    if (/[\x00-\x1f\x7f]/.test(trimmed)) { setError(t('config.webuiKey.error.invalid')); return; }
    if (trimmed !== confirmed) { setError(t('config.webuiKey.error.mismatch')); return; }
    setSaving(true);
    try {
      await onSave(trimmed);
      discard();
      setRevealedSecret(null);
      feedback.showNotice(t('config.webuiKey.notice.updated'), 'success');
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div id="config-native-management" tabIndex={-1} className="config-service-row-group" aria-labelledby="config-management-key-title">
      {pending ? <NativeSkeleton rows={1} /> : (
        <>
          <div className="config-service-row">
            <div className="config-service-row-info">
              <div className="config-service-row-label">
                <span id="config-management-key-title">{t('config.webuiKey.title')}</span>
                <SettingsHelp label={t('config.webuiKey.title')}>{t('config.webuiKey.description')} {t('config.webuiKey.securityHint')}</SettingsHelp>
              </div>
              <p className="config-service-row-desc">{st('coreManagementKeySubtitle')}</p>
            </div>
            <div className="config-service-row-controls">
              <span className={`config-service-key-status${configured ? '' : ' is-unset'}`}>
                <span className="config-service-key-dot" aria-hidden="true" />
                {readable && settings?.managementSecretMasked ? (
                  <code className="config-service-key-masked">{settings.managementSecretMasked}</code>
                ) : (
                  st(configured ? 'coreManagementKeyConfigured' : 'coreManagementKeyUnset')
                )}
              </span>
              {readable ? (
                <div className="config-service-key-actions">
                  <button
                    type="button"
                    className={`icon-button quiet small-button${revealedSecret !== null ? ' is-revealed' : ''}`}
                    disabled={controlsDisabled || revealing}
                    aria-pressed={revealedSecret !== null}
                    onClick={() => void toggleReveal()}
                    title={revealedSecret !== null ? t('config.keys.hide') : t('config.keys.show')}
                    aria-label={revealedSecret !== null ? t('config.keys.hide') : t('config.keys.show')}
                  >
                    {revealedSecret !== null ? <Eye size={15} strokeWidth={1.75} aria-hidden="true" /> : <EyeOff size={15} strokeWidth={1.75} aria-hidden="true" />}
                  </button>
                  <button
                    type="button"
                    className="icon-button quiet small-button"
                    disabled={controlsDisabled}
                    onClick={() => void copyCurrentKey()}
                    title={copied ? t('ui.config.webuiKey.copied') : t('ui.config.webuiKey.copy')}
                    aria-label={copied ? t('ui.config.webuiKey.copied') : t('ui.config.webuiKey.copy')}
                  >
                    {copied ? <Check size={15} aria-hidden="true" /> : <Copy size={15} aria-hidden="true" />}
                  </button>
                </div>
              ) : null}
              {!open ? (
                <button
                  type="button"
                  className="secondary-button compact-button"
                  disabled={controlsDisabled}
                  aria-expanded={false}
                  onClick={() => { setError(''); setOpen(true); }}
                >
                  {st('coreManagementKeyChange')}
                </button>
              ) : null}
            </div>
          </div>

          {revealedSecret !== null ? (
            <div className="config-service-key-reveal" role="status">
              <code>{revealedSecret}</code>
            </div>
          ) : null}

          {settings?.managementSecretConfigured === false ? (
            <Notice tone="info" variant="text">{templateText(templateMessages.managementDisabled, locale)}</Notice>
          ) : null}

          {settings?.managementSecretIsLegacyDefault ? (
            <Notice
              tone="warn"
              className="config-security-notice"
              action={(
                <button
                  type="button"
                  className="secondary-button compact-button"
                  disabled={controlsDisabled}
                  onClick={() => void regenerateLegacy()}
                >
                  {t('ui.config.security.regenerateNow')}
                </button>
              )}
            >
              {t('ui.config.security.legacyManagementKeyWarn')}
            </Notice>
          ) : null}

          {open ? (
            <form className="surface-section config-service-key-drawer" onSubmit={(e) => void submit(e)}>
              <div className="config-service-key-inputs">
                <div className="config-service-key-field">
                  <label className="config-field-label" htmlFor="config-core-management-new-key">{t('config.webuiKey.newKey')}</label>
                  <SecretInput
                    id="config-core-management-new-key"
                    value={nextKey}
                    revealed={showInput}
                    maxLength={512}
                    onToggleReveal={() => setShowInput((v) => !v)}
                    onChange={(v) => { setNextKey(v); setError(''); }}
                    disabled={controlsDisabled}
                    invalid={Boolean(error)}
                    placeholder={t('config.webuiKey.placeholder')}
                    autoComplete="new-password"
                    showLabel={t('config.keys.show')}
                    hideLabel={t('config.keys.hide')}
                  />
                </div>
                <div className="config-service-key-field">
                  <label className="config-field-label" htmlFor="config-core-management-confirm-key">{t('config.webuiKey.confirmKey')}</label>
                  <SecretInput
                    id="config-core-management-confirm-key"
                    value={confirmKey}
                    revealed={showInput}
                    maxLength={512}
                    onToggleReveal={() => setShowInput((v) => !v)}
                    onChange={(v) => { setConfirmKey(v); setError(''); }}
                    disabled={controlsDisabled}
                    invalid={Boolean(error)}
                    placeholder={t('config.webuiKey.confirmPlaceholder')}
                    autoComplete="new-password"
                    showLabel={t('config.keys.show')}
                    hideLabel={t('config.keys.hide')}
                  />
                </div>
              </div>
              {error ? <Notice tone="error" variant="text" className="config-field-error">{error}</Notice> : null}
              <div className="config-service-key-drawer-footer">
                <button type="button" className="secondary-button compact-button" disabled={controlsDisabled} onClick={generateKey}>
                  {t('config.webuiKey.generate')}
                </button>
                <div className="config-inline-dirty-actions">
                  <button type="button" className="secondary-button compact-button" disabled={controlsDisabled} onClick={discard}>{t('common.cancel')}</button>
                  <button type="submit" className="primary-button compact-button" disabled={controlsDisabled || !nextKey.trim()}>
                    <Check size={16} aria-hidden="true" />
                    {saving ? t('common.saving') : t('config.webuiKey.save')}
                  </button>
                </div>
              </div>
            </form>
          ) : null}
        </>
      )}
      <FloatingNotice key={feedback.revision} notice={feedback.notice} onDismiss={feedback.clearNotice} />
    </div>
  );
}

function WebUiPasswordRow({ busy, setBusy }: { busy: boolean; setBusy: (busy: boolean) => void }) {
  const { t, locale } = useI18n();
  const st = (k: keyof typeof settingsMessages) => templateText(settingsMessages[k], locale);
  const feedback = useAppNotice();
  const [open, setOpen] = useState(false);
  const [current, setCurrent] = useState('');
  const [nextPw, setNextPw] = useState('');
  const [confirmPw, setConfirmPw] = useState('');
  const [show, setShow] = useState(false);
  const [error, setError] = useState('');
  const [saving, setSaving] = useState(false);

  const discard = () => { setCurrent(''); setNextPw(''); setConfirmPw(''); setShow(false); setError(''); setOpen(false); };

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (busy || saving) return;
    feedback.clearNotice();
    setError('');
    if (!current.trim()) { setError(t('ui.webLogin.emptyPassword')); return; }
    if (nextPw.trim().length < 8) { setError(t('ui.webLogin.tooShort')); return; }
    if (nextPw !== confirmPw) { setError(t('ui.webLogin.mismatch')); return; }
    setSaving(true);
    setBusy(true);
    try {
      await webAuth.changePassword(current, nextPw);
      discard();
      feedback.showNotice(t('ui.webLogin.updated'), 'success');
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
      setBusy(false);
    }
  };

  const fields = [
    { id: 'config-webui-current-password', label: t('ui.webLogin.currentPassword'), autoComplete: 'current-password', placeholder: t('ui.webLogin.passwordPlaceholder'), value: current, set: setCurrent },
    { id: 'config-webui-new-password', label: t('ui.webLogin.newPassword'), autoComplete: 'new-password', placeholder: t('ui.webLogin.setupPasswordPlaceholder'), value: nextPw, set: setNextPw },
    { id: 'config-webui-confirm-password', label: t('ui.webLogin.confirmPassword'), autoComplete: 'new-password', placeholder: t('ui.webLogin.setupConfirmPlaceholder'), value: confirmPw, set: setConfirmPw },
  ];

  return (
    <div id="config-webui-password" tabIndex={-1} className="config-service-row-group">
      <div className="config-service-row">
        <div className="config-service-row-info">
          <div className="config-service-row-label">
            <span>{st('webUiPasswordTitle')}</span>
            <SettingsHelp label={st('webUiPasswordTitle')}>{st('webUiPasswordHelp')}</SettingsHelp>
          </div>
          <p className="config-service-row-desc">{st('webUiPasswordSubtitle')}</p>
        </div>
        <div className="config-service-row-controls">
          <span className="config-service-key-status">
            <span className="config-service-key-dot" aria-hidden="true" />
            {st('coreManagementKeyConfigured')}
          </span>
          {!open ? (
            <button type="button" className="secondary-button compact-button" disabled={busy} aria-expanded={false} onClick={() => { setError(''); setOpen(true); }}>
              {st('webUiPasswordChange')}
            </button>
          ) : null}
        </div>
      </div>

      {open ? (
        <form className="surface-section config-service-key-drawer" onSubmit={(e) => void submit(e)}>
          <div className="config-service-key-inputs config-service-key-inputs-3">
            {fields.map((f) => (
              <div key={f.id} className="config-service-key-field">
                <label className="config-field-label" htmlFor={f.id}>{f.label}</label>
                <SecretInput
                  id={f.id}
                  value={f.value}
                  revealed={show}
                  onToggleReveal={() => setShow((v) => !v)}
                  onChange={(v) => { f.set(v); setError(''); }}
                  disabled={busy}
                  invalid={Boolean(error)}
                  placeholder={f.placeholder}
                  autoComplete={f.autoComplete}
                  showLabel={t('ui.webLogin.showPassword')}
                  hideLabel={t('ui.webLogin.hidePassword')}
                />
              </div>
            ))}
          </div>
          {error ? <Notice tone="error" variant="text" className="config-field-error">{error}</Notice> : null}
          <div className="config-service-key-drawer-footer">
            <div className="config-inline-dirty-actions">
              <button type="button" className="secondary-button compact-button" disabled={busy} onClick={discard}>{t('common.cancel')}</button>
              <button type="submit" className="primary-button compact-button" disabled={busy || !current.trim() || !nextPw}>
                <Check size={16} aria-hidden="true" />
                {t(saving ? 'ui.webLogin.saving' : 'ui.webLogin.save')}
              </button>
            </div>
          </div>
        </form>
      ) : null}
      <FloatingNotice key={feedback.revision} notice={feedback.notice} onDismiss={feedback.clearNotice} />
    </div>
  );
}

export function GeneralServiceCards({
  settings,
  tlsSettings,
  external,
  pending,
  coreUnavailable,
  busyAction,
  hostDraft,
  portDraft,
  hostError,
  portError,
  networkDirty,
  networkDisabled,
  networkFeedback,
  onHostChange,
  onPortChange,
  onNetworkDiscard,
  onNetworkSave,
  onSaveManagementSecret,
  onOpenWebUi,
  webUiNetworkSupported,
  webUiPasswordSupported,
  webUiNetwork,
  webUiNetworkLoading,
  webUiHostDraft,
  webUiPortDraft,
  webUiHostError,
  webUiPortError,
  webUiNetworkDirty,
  webUiNetworkOverridden,
  webUiNetworkFeedback,
  onWebUiHostChange,
  onWebUiPortChange,
  onWebUiDiscard,
  onWebUiSave,
  onSetWebUiPasswordBusy,
  outboundProxy,
  detectedProxyUrl,
  outboundProxyDirty,
  outboundProxyDisabled,
  outboundProxyError,
  outboundProxyFeedback,
  onOutboundProxyChange,
  onOutboundProxySave,
  githubTokenDraft,
  githubTokenDirty,
  githubTokenDisabled,
  githubTokenLoading,
  githubTokenError,
  githubTokenFeedback,
  onGithubTokenChange,
  onGithubTokenDiscard,
  onGithubTokenSave,
}: {
  settings: CoreConfigSettings | null;
  tlsSettings: CoreTlsSettings | null;
  external: boolean;
  pending: boolean;
  coreUnavailable: boolean;
  busyAction: string | null;
  hostDraft: string;
  portDraft: string;
  hostError: string;
  portError: string;
  networkDirty: boolean;
  networkDisabled: boolean;
  networkFeedback: ReturnType<typeof useAppNotice>;
  onHostChange: (host: string) => void;
  onPortChange: (port: string) => void;
  onNetworkDiscard: () => void;
  onNetworkSave: () => void;
  onSaveManagementSecret: (secretKey: string) => Promise<void>;
  onOpenWebUi: () => void;
  webUiNetworkSupported: boolean;
  webUiPasswordSupported: boolean;
  webUiNetwork: WebUiNetworkSettings | null;
  webUiNetworkLoading: boolean;
  webUiHostDraft: string;
  webUiPortDraft: string;
  webUiHostError: string;
  webUiPortError: string;
  webUiNetworkDirty: boolean;
  webUiNetworkOverridden: boolean;
  webUiNetworkFeedback: ReturnType<typeof useAppNotice>;
  onWebUiHostChange: (host: string) => void;
  onWebUiPortChange: (port: string) => void;
  onWebUiDiscard: () => void;
  onWebUiSave: () => void;
  onSetWebUiPasswordBusy: (busy: boolean) => void;
  outboundProxy: Pick<CoreConfigSettings, 'proxyUrl' | 'proxyOverride'>;
  detectedProxyUrl: string;
  outboundProxyDirty: boolean;
  outboundProxyDisabled: boolean;
  outboundProxyError: boolean;
  outboundProxyFeedback: ReturnType<typeof useAppNotice>;
  onOutboundProxyChange: (draft: Pick<CoreConfigSettings, 'proxyUrl' | 'proxyOverride'> | null) => void;
  onOutboundProxySave: (e: FormEvent) => void;
  githubTokenDraft: string;
  githubTokenDirty: boolean;
  githubTokenDisabled: boolean;
  githubTokenLoading: boolean;
  githubTokenError: string;
  githubTokenFeedback: ReturnType<typeof useAppNotice>;
  onGithubTokenChange: (value: string) => void;
  onGithubTokenDiscard: () => void;
  onGithubTokenSave: (e: FormEvent) => void;
}) {
  const { t, locale } = useI18n();
  const st = (k: keyof typeof settingsMessages) => templateText(settingsMessages[k], locale);
  const [githubTokenRevealed, setGithubTokenRevealed] = useState(false);
  const [githubTokenOpenError, setGithubTokenOpenError] = useState('');
  const normHost = hostDraft.trim().replace(/^\[|\]$/g, '').toLowerCase();
  const allowLan = normHost === '0.0.0.0' || normHost === '::';
  const normWebHost = webUiHostDraft.trim().replace(/^\[|\]$/g, '');
  const webAllowLan = normWebHost === '0.0.0.0' || normWebHost === '::';

  return (
    <>
      <section id="config-service-access" tabIndex={-1} className="panel surface-card config-service-access-card" aria-labelledby="config-service-access-title">
        <div className="config-panel-heading">
          <div className="config-heading-title">
            <Network size={16} aria-hidden="true" />
            <h2 id="config-service-access-title">{st('serviceAccessTitle')}</h2>
          </div>
          <div className="config-heading-actions">
            {busyAction === 'network' || busyAction === 'management-secret' || busyAction === 'webui-network' || busyAction === 'webui-password' ? <span className="state-pill">{t('common.saving')}</span> : null}
            <button type="button" className="secondary-button compact-button" disabled={coreUnavailable} onClick={onOpenWebUi} title={settings ? webUiManagementUrl(settings.port, tlsSettings?.enabled, settings.host) : undefined}>
              {t('config.webuiKey.open')}
            </button>
          </div>
        </div>

        <div className="config-service-rows">
          <div id="config-native-network" tabIndex={-1} className="config-service-row-group" aria-labelledby="config-network-section-title">
            {pending ? <NativeSkeleton /> : (
              <div className="config-service-row">
                <div className="config-service-row-info">
                  <div className="config-service-row-label">
                    <span id="config-network-section-title">{st('nativeNetwork')}</span>
                    <SettingsHelp label={st('nativeNetwork')}>{templateText(templateMessages.hostHint, locale)} {t('config.network.portHint')}</SettingsHelp>
                  </div>
                  <p className="config-service-row-desc">{st('nativeNetworkSubtitle')}</p>
                </div>
                <div className="config-service-row-controls">
                  <label className="config-proxy-system-toggle" title={t('kernel.control.lanRestartHint')}>
                    <span>{t('kernel.control.allowLan')}</span>
                    <Switch aria-label={t('kernel.control.allowLanAria')} checked={allowLan} disabled={networkDisabled} onChange={(e) => onHostChange(e.currentTarget.checked ? '0.0.0.0' : '127.0.0.1')} />
                  </label>
                  <div className={`config-service-endpoint${hostError || portError ? ' is-error' : ''}`}>
                    <label className="sr-only" htmlFor="config-input-config-network-listenHost">{t('config.network.listenHost')}</label>
                    <input id="config-input-config-network-listenHost" className="config-service-host-input" type="text" spellCheck={false} autoComplete="off" value={hostDraft} disabled={networkDisabled} placeholder="127.0.0.1" aria-invalid={Boolean(hostError)} aria-describedby={hostError ? 'config-network-host-error' : undefined} title={hostError || templateText(templateMessages.hostHint, locale)} onChange={(e) => onHostChange(e.currentTarget.value)} />
                    <span className="config-service-colon" aria-hidden="true">:</span>
                    <label className="sr-only" htmlFor="config-input-config-network-port">{t('config.network.port')}</label>
                    <input id="config-input-config-network-port" className="config-service-port-input" type="text" inputMode="numeric" pattern="[0-9]*" maxLength={5} value={portDraft} disabled={networkDisabled} placeholder="8317" aria-invalid={Boolean(portError)} aria-describedby={portError ? 'config-network-port-error' : undefined} title={portError || t('config.network.portHint')} onChange={(e) => onPortChange(e.currentTarget.value.replace(/\D/g, '').slice(0, 5))} />
                  </div>
                </div>
              </div>
            )}
            {hostError ? <Notice tone="error" variant="text" id="config-network-host-error" className="config-field-error">{hostError}</Notice> : null}
            {portError ? <Notice tone="error" variant="text" id="config-network-port-error" className="config-field-error">{portError}</Notice> : null}
            <FloatingNotice key={networkFeedback.revision} notice={networkFeedback.notice} onDismiss={networkFeedback.clearNotice} />
            {networkDirty ? (
              <div className="config-card-dirty-footer config-service-row-footer">
                <span className="config-card-dirty-hint"><AlertCircle size={14} aria-hidden="true" /><span>{st(external ? 'externalRestart' : 'restart')}</span></span>
                <DirtyActions disabled={networkDisabled} saving={busyAction === 'network'} discardLabel={t('agents.catalog.discard')} saveLabel={t('common.save')} savingLabel={t('common.saving')} onDiscard={onNetworkDiscard} onSave={onNetworkSave} />
              </div>
            ) : null}
          </div>

          <CoreManagementKeyRow
            settings={settings}
            pending={pending}
            disabled={coreUnavailable || busyAction !== null}
            onSave={onSaveManagementSecret}
          />

          {webUiNetworkSupported ? (
            <div id="config-webui-network" tabIndex={-1} className="config-service-row-group" aria-labelledby="config-webui-network-title">
              {webUiNetworkLoading ? <NativeSkeleton /> : (
                <div className="config-service-row">
                  <div className="config-service-row-info">
                    <div className="config-service-row-label">
                      <span id="config-webui-network-title">{st('webUiNetworkTitle')}</span>
                      <SettingsHelp label={st('webUiNetworkTitle')}>{st('webUiNetworkHostHint')}{webUiNetworkOverridden ? ` ${st('webUiNetworkOverrideNotice')}` : ''}</SettingsHelp>
                    </div>
                    <p className="config-service-row-desc">{st('webUiNetworkSubtitle')}</p>
                    {webUiNetwork && (webUiNetworkOverridden || webUiNetwork.restartRequired) ? (
                      <div className="config-service-row-meta">
                        <span className={`config-service-meta-item ${webUiNetworkOverridden ? 'is-warn' : 'is-info'}`} title={st(webUiNetworkOverridden ? 'webUiNetworkOverrideNotice' : 'webUiNetworkRestartPending')}>
                          <span className="config-service-meta-dot" aria-hidden="true" />
                          <span>{st('webUiNetworkActivePrefix')}</span>
                          <code>{formatListenAddress(webUiNetwork.activeHost, webUiNetwork.activePort)}</code>
                          <span aria-hidden="true">·</span>
                          <span>{st(webUiNetworkOverridden ? 'webUiNetworkOverrideShort' : 'webUiNetworkRestartPendingShort')}</span>
                        </span>
                      </div>
                    ) : null}
                  </div>
                  <div className="config-service-row-controls">
                    <label className="config-proxy-system-toggle" title={st('webUiNetworkRestartHint')}>
                      <span>{t('kernel.control.allowLan')}</span>
                      <Switch aria-label={`${st('webUiNetworkTitle')} ${t('kernel.control.allowLanAria')}`} checked={webAllowLan} disabled={webUiNetworkLoading || busyAction !== null} onChange={(e) => onWebUiHostChange(e.currentTarget.checked ? '0.0.0.0' : '127.0.0.1')} />
                    </label>
                    <div className={`config-service-endpoint${webUiHostError || webUiPortError ? ' is-error' : ''}`}>
                      <label className="sr-only" htmlFor="config-input-webui-listen-host">{t('config.network.listenHost')}</label>
                      <input id="config-input-webui-listen-host" className="config-service-host-input" type="text" spellCheck={false} autoComplete="off" value={webUiHostDraft} disabled={busyAction !== null || !webUiNetwork} placeholder="127.0.0.1" aria-invalid={Boolean(webUiHostError)} aria-describedby={webUiHostError ? 'config-webui-host-error' : undefined} title={webUiHostError || st('webUiNetworkHostHint')} onChange={(e) => onWebUiHostChange(e.currentTarget.value)} />
                      <span className="config-service-colon" aria-hidden="true">:</span>
                      <label className="sr-only" htmlFor="config-input-webui-listen-port">{t('config.network.port')}</label>
                      <input id="config-input-webui-listen-port" className="config-service-port-input" type="text" inputMode="numeric" pattern="[0-9]*" maxLength={5} value={webUiPortDraft} disabled={busyAction !== null || !webUiNetwork} placeholder="9317" aria-invalid={Boolean(webUiPortError)} aria-describedby={webUiPortError ? 'config-webui-port-error' : undefined} title={webUiPortError || st('webUiNetworkPortHint')} onChange={(e) => onWebUiPortChange(e.currentTarget.value.replace(/\D/g, '').slice(0, 5))} />
                    </div>
                  </div>
                </div>
              )}
              {webUiHostError ? <Notice tone="error" variant="text" id="config-webui-host-error" className="config-field-error">{webUiHostError}</Notice> : null}
              {webUiPortError ? <Notice tone="error" variant="text" id="config-webui-port-error" className="config-field-error">{webUiPortError}</Notice> : null}
              <FloatingNotice key={webUiNetworkFeedback.revision} notice={webUiNetworkFeedback.notice} onDismiss={webUiNetworkFeedback.clearNotice} />
              {webUiNetworkDirty ? (
                <div className="config-card-dirty-footer config-service-row-footer">
                  <span className="config-card-dirty-hint"><AlertCircle size={14} aria-hidden="true" /><span>{st('webUiNetworkRestartHint')}</span></span>
                  <DirtyActions disabled={busyAction !== null} saving={busyAction === 'webui-network'} discardLabel={t('agents.catalog.discard')} saveLabel={t('common.save')} savingLabel={t('common.saving')} onDiscard={onWebUiDiscard} onSave={onWebUiSave} />
                </div>
              ) : null}
            </div>
          ) : null}

          {webUiPasswordSupported ? <WebUiPasswordRow busy={busyAction !== null} setBusy={onSetWebUiPasswordBusy} /> : null}
        </div>
      </section>

      {!external && (
        <section id="config-system-proxy" tabIndex={-1} className="panel surface-card config-outbound-proxy-section" aria-labelledby="config-outbound-proxy-title">
          <form className="config-outbound-proxy-form" onSubmit={onOutboundProxySave}>
            <div className="config-panel-heading">
              <div className="config-heading-title"><Link2 size={16} aria-hidden="true" /><h2 id="config-outbound-proxy-title">{st('outboundProxyTitle')}</h2></div>
              <div className="config-heading-actions">
                {busyAction === 'outbound-proxy' ? <span className="state-pill">{t('common.saving')}</span> : null}
                <label className="config-proxy-system-toggle" title={t('config.network.systemProxyHint')}>
                  <span>{t('config.network.systemProxy')}</span>
                  <Switch checked={!outboundProxy.proxyOverride} disabled={outboundProxyDisabled} onChange={(e) => onOutboundProxyChange({ proxyUrl: outboundProxy.proxyUrl, proxyOverride: !e.currentTarget.checked })} />
                </label>
              </div>
            </div>
            <div className="config-network-field config-proxy-field">
              <span className="config-field-label">
                <label htmlFor="config-network-proxy-url">{t('config.network.proxyUrl')}</label>
                <SettingsHelp label={t('config.network.proxyUrl')}>{t('config.network.proxyHint')}</SettingsHelp>
              </span>
              <input
                id="config-network-proxy-url"
                className={`config-network-input ${outboundProxyError ? 'error' : ''}`}
                type="text"
                spellCheck={false}
                autoComplete="off"
                value={outboundProxy.proxyOverride ? outboundProxy.proxyUrl : detectedProxyUrl}
                disabled={outboundProxyDisabled || !outboundProxy.proxyOverride}
                placeholder={outboundProxy.proxyOverride ? t('config.network.proxyPlaceholder') : t('config.network.systemProxy')}
                aria-invalid={outboundProxyError}
                aria-describedby={outboundProxyError ? 'config-network-proxy-url-error' : undefined}
                onChange={(e) => onOutboundProxyChange({ proxyOverride: true, proxyUrl: e.currentTarget.value })}
              />
              {outboundProxyError ? <Notice tone="error" variant="text" id="config-network-proxy-url-error" className="config-field-error">{t('config.error.proxyUrlScheme')}</Notice> : null}
            </div>
            {outboundProxyDirty ? (
              <div className="config-card-dirty-footer">
                <DirtyActions submit disabled={outboundProxyDisabled} saving={busyAction === 'outbound-proxy'} discardLabel={t('agents.catalog.discard')} saveLabel={t('common.save')} savingLabel={t('common.saving')} onDiscard={() => onOutboundProxyChange(null)} />
              </div>
            ) : null}
          </form>
          <FloatingNotice key={outboundProxyFeedback.revision} notice={outboundProxyFeedback.notice} onDismiss={outboundProxyFeedback.clearNotice} />
        </section>
      )}
      <section id="config-github-token" tabIndex={-1} className="panel surface-card config-github-token-section" aria-labelledby="config-github-token-title">
        <form className="config-outbound-proxy-form" onSubmit={onGithubTokenSave}>
          <div className="config-panel-heading">
            <div className="config-heading-title">
              <KeyRound size={16} aria-hidden="true" />
              <h2 id="config-github-token-title">{st('githubTokenTitle')}</h2>
              <SettingsHelp label={st('githubTokenTitle')}>{st('githubTokenHelp')}</SettingsHelp>
            </div>
            <div className="config-heading-actions">
              {busyAction === 'github-token' ? <span className="state-pill">{t('common.saving')}</span> : null}
            </div>
          </div>
          {githubTokenLoading ? <NativeSkeleton /> : (
            <div className="config-github-token-body">
              <div className="config-github-token-row">
                <div className="config-github-token-input-wrap">
                  <label className="sr-only" htmlFor="config-input-github-token">{st('githubTokenTitle')}</label>
                  <input
                    id="config-input-github-token"
                    className={`config-network-input config-github-token-input${githubTokenError ? ' error' : ''}`}
                    type={githubTokenRevealed ? 'text' : 'password'}
                    spellCheck={false}
                    autoComplete="new-password"
                    placeholder="ghp_…"
                    value={githubTokenDraft}
                    disabled={githubTokenDisabled}
                    aria-invalid={Boolean(githubTokenError)}
                    aria-describedby="config-github-token-hint"
                    onChange={(e) => { onGithubTokenChange(e.currentTarget.value); setGithubTokenOpenError(''); }}
                  />
                  <button
                    type="button"
                    className={`config-github-token-toggle${githubTokenRevealed ? ' is-revealed' : ''}`}
                    disabled={githubTokenDisabled}
                    aria-pressed={githubTokenRevealed}
                    aria-label={st(githubTokenRevealed ? 'githubTokenHide' : 'githubTokenShow')}
                    title={st(githubTokenRevealed ? 'githubTokenHide' : 'githubTokenShow')}
                    onClick={() => setGithubTokenRevealed((current) => !current)}
                  >
                    {githubTokenRevealed ? <Eye size={15} strokeWidth={1.75} aria-hidden="true" /> : <EyeOff size={15} strokeWidth={1.75} aria-hidden="true" />}
                  </button>
                </div>
                <button
                  type="button"
                  className="secondary-button config-github-token-create-button"
                  onClick={() => {
                    setGithubTokenOpenError('');
                    void openExternalUrl({ url: GITHUB_TOKEN_CREATE_URL }).catch((cause) => {
                      setGithubTokenOpenError(cause instanceof Error ? cause.message : String(cause));
                    });
                  }}
                >
                  <ExternalLink size={15} aria-hidden="true" />
                  {st('githubTokenCreate')}
                </button>
              </div>
              <p id="config-github-token-hint" className="config-github-token-hint">{st('githubTokenCreateHint')}</p>
              {githubTokenError ? <Notice tone="error" variant="text" className="config-field-error">{githubTokenError}</Notice> : null}
              {githubTokenOpenError ? <Notice tone="error" variant="text" className="config-field-error">{githubTokenOpenError}</Notice> : null}
            </div>
          )}
          {githubTokenDirty ? (
            <div className="config-card-dirty-footer">
              <DirtyActions submit disabled={githubTokenDisabled} saving={busyAction === 'github-token'} discardLabel={t('agents.catalog.discard')} saveLabel={t('common.save')} savingLabel={t('common.saving')} onDiscard={onGithubTokenDiscard} />
            </div>
          ) : null}
        </form>
        <FloatingNotice key={githubTokenFeedback.revision} notice={githubTokenFeedback.notice} onDismiss={githubTokenFeedback.clearNotice} />
      </section>
    </>
  );
}
