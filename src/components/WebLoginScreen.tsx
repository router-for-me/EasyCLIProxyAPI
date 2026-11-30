import { useState, type FormEvent } from 'react';
import { Eye, EyeOff, KeyRound, Lock, LogOut } from 'lucide-react';
import appLogo from '../assets/logo.jpg';
import { useI18n } from '../i18n';
import { isWebUi, useWebAuthStatus, webAuth } from '../services/platform';
import { Dialog } from './Dialog';
import { Notice } from './Notice';
import './WebLoginScreen.css';

export function WebLoginScreen({ version }: { version?: string }) {
  const { t } = useI18n();
  const auth = useWebAuthStatus();
  const isManagementKeyMode = auth.authMode === 'management-key';
  const isSetup = auth.needsSetup;
  const [password, setPassword] = useState('');
  const [confirmPassword, setConfirmPassword] = useState('');
  const [remember, setRemember] = useState(false);
  const [visible, setVisible] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState('');

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    if (isSetup) {
      if (password.length < 8) {
        setError(t('ui.webLogin.tooShort'));
        return;
      }
      if (password !== confirmPassword) {
        setError(t('ui.webLogin.mismatch'));
        return;
      }
      setSubmitting(true);
      setError('');
      try {
        await webAuth.setupPassword(password, remember);
        setPassword('');
        setConfirmPassword('');
      } catch (cause) {
        setError(cause instanceof Error ? cause.message : String(cause));
      } finally {
        setSubmitting(false);
      }
      return;
    }

    if (!password.trim()) {
      setError(t(isManagementKeyMode ? 'ui.webLogin.emptyManagementKey' : 'ui.webLogin.emptyPassword'));
      return;
    }
    setSubmitting(true);
    setError('');
    try {
      await webAuth.login(password, remember);
      setPassword('');
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="web-login-shell">
      <div className="web-login-card" role="main">
        <div className="web-login-header">
          <img className="web-login-logo" src={appLogo} alt="" aria-hidden="true" />
          <div>
            <h1 className="web-login-title">EasyCLIProxyAPI</h1>
            <p className="web-login-subtitle">
              {t(isSetup ? 'ui.webLogin.setupSubtitle' : 'ui.webLogin.subtitle')}
              {version ? ` · v${version}` : ''}
            </p>
          </div>
        </div>

        {isSetup ? <Notice tone="info">{t('ui.webLogin.setupIntro')}</Notice> : null}
        {error ? <Notice tone="error">{error}</Notice> : null}

        <form className="web-login-form" onSubmit={(e) => void handleSubmit(e)}>
          <label className="web-login-field">
            <span className="web-login-label">
              {t(
                isSetup
                  ? 'ui.webLogin.newPassword'
                  : (isManagementKeyMode ? 'ui.webLogin.managementKeyLabel' : 'ui.webLogin.passwordLabel'),
              )}
            </span>
            <span className="web-login-input-wrap">
              <input
                type={visible ? 'text' : 'password'}
                className="web-login-input"
                autoComplete={isSetup ? 'new-password' : 'current-password'}
                autoFocus
                disabled={submitting}
                placeholder={t(
                  isSetup
                    ? 'ui.webLogin.setupPasswordPlaceholder'
                    : (isManagementKeyMode
                      ? 'ui.webLogin.managementKeyPlaceholder'
                      : 'ui.webLogin.passwordPlaceholder'),
                )}
                value={password}
                onChange={(event) => {
                  setPassword(event.target.value);
                  setError('');
                }}
              />
              <button
                type="button"
                className="icon-button quiet ghost tiny-button web-login-toggle-visibility"
                aria-label={t(visible ? 'ui.webLogin.hidePassword' : 'ui.webLogin.showPassword')}
                onClick={() => setVisible((v) => !v)}
              >
                {visible ? <EyeOff size={15} aria-hidden="true" /> : <Eye size={15} aria-hidden="true" />}
              </button>
            </span>
          </label>

          {isSetup ? (
            <label className="web-login-field">
              <span className="web-login-label">{t('ui.webLogin.confirmPassword')}</span>
              <span className="web-login-input-wrap">
                <input
                  type={visible ? 'text' : 'password'}
                  className="web-login-input"
                  autoComplete="new-password"
                  disabled={submitting}
                  placeholder={t('ui.webLogin.setupConfirmPlaceholder')}
                  value={confirmPassword}
                  onChange={(event) => {
                    setConfirmPassword(event.target.value);
                    setError('');
                  }}
                />
                <button
                  type="button"
                  className="icon-button quiet ghost tiny-button web-login-toggle-visibility"
                  aria-label={t(visible ? 'ui.webLogin.hidePassword' : 'ui.webLogin.showPassword')}
                  onClick={() => setVisible((v) => !v)}
                >
                  {visible ? <EyeOff size={15} aria-hidden="true" /> : <Eye size={15} aria-hidden="true" />}
                </button>
              </span>
            </label>
          ) : null}

          <label className="web-login-remember">
            <input
              type="checkbox"
              checked={remember}
              disabled={submitting}
              onChange={(event) => setRemember(event.currentTarget.checked)}
            />
            <span>{t('ui.webLogin.rememberMe')}</span>
          </label>

          <button
            type="submit"
            className="primary-button web-login-submit"
            disabled={submitting}
          >
            <Lock size={15} aria-hidden="true" />
            <span>
              {t(
                isSetup
                  ? (submitting ? 'ui.webLogin.setupSubmitting' : 'ui.webLogin.setupSubmit')
                  : (submitting ? 'ui.webLogin.signingIn' : 'ui.webLogin.signIn'),
              )}
            </span>
          </button>
        </form>

        <p className="web-login-hint">
          {t(
            isSetup
              ? 'ui.webLogin.setupHint'
              : (isManagementKeyMode ? 'ui.webLogin.managementKeyFirstRunHint' : 'ui.webLogin.firstRunHint'),
          )}
        </p>
      </div>
    </div>
  );
}

export function WebAccountControls({
  isRailMode = false,
  railTooltipHandlers,
}: {
  isRailMode?: boolean;
  railTooltipHandlers?: (targetId: string, label: string, meta?: string) => Record<string, unknown>;
} = {}) {
  const { t } = useI18n();
  const auth = useWebAuthStatus();
  const isManagementKeyMode = auth.authMode === 'management-key';
  const [passwordDialogOpen, setPasswordDialogOpen] = useState(false);
  const [currentPassword, setCurrentPassword] = useState('');
  const [newPassword, setNewPassword] = useState('');
  const [confirmPassword, setConfirmPassword] = useState('');
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const [success, setSuccess] = useState('');

  if (!isWebUi() || !auth.authRequired) {
    return null;
  }

  const changeLabel = t(
    isManagementKeyMode ? 'ui.webLogin.changeManagementKey' : 'ui.webLogin.changePassword',
  );
  const sidebarChangeLabel = t(
    isManagementKeyMode ? 'ui.webLogin.sidebarManagementKey' : 'ui.webLogin.changePassword',
  );

  const closeDialog = () => {
    setPasswordDialogOpen(false);
    setCurrentPassword('');
    setNewPassword('');
    setConfirmPassword('');
    setError('');
    setSuccess('');
  };

  const handleSavePassword = async (event: FormEvent) => {
    event.preventDefault();
    setError('');
    setSuccess('');
    if (newPassword.trim().length < 8) {
      setError(t('ui.webLogin.tooShort'));
      return;
    }
    if (newPassword !== confirmPassword) {
      setError(t('ui.webLogin.mismatch'));
      return;
    }
    setSaving(true);
    try {
      await webAuth.changePassword(currentPassword, newPassword);
      setSuccess(
        t(isManagementKeyMode ? 'ui.webLogin.managementKeyUpdated' : 'ui.webLogin.updated'),
      );
      setCurrentPassword('');
      setNewPassword('');
      setConfirmPassword('');
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  return (
    <>
      <button
        type="button"
        className="sidebar-link"
        aria-label={changeLabel}
        title={isRailMode ? undefined : changeLabel}
        onClick={() => setPasswordDialogOpen(true)}
        {...(railTooltipHandlers ? railTooltipHandlers('footer-web-password', changeLabel) : {})}
      >
        <KeyRound size={14} strokeWidth={1.75} aria-hidden="true" />
        <span>{sidebarChangeLabel}</span>
      </button>
      <button
        type="button"
        className="sidebar-link"
        aria-label={t('ui.webLogin.logout')}
        title={isRailMode ? undefined : t('ui.webLogin.logout')}
        onClick={() => void webAuth.logout()}
        {...(railTooltipHandlers ? railTooltipHandlers('footer-web-logout', t('ui.webLogin.logout')) : {})}
      >
        <LogOut size={14} strokeWidth={1.75} aria-hidden="true" />
        <span>{t('ui.webLogin.logout')}</span>
      </button>

      {passwordDialogOpen ? (
        <Dialog
          className="config-dialog web-password-dialog"
          size="sm"
          title={changeLabel}
          onClose={closeDialog}
          closeDisabled={saving}
        >
          {error ? <Notice tone="error">{error}</Notice> : null}
          {success ? <Notice tone="success">{success}</Notice> : null}
          <form className="web-login-form" onSubmit={(e) => void handleSavePassword(e)}>
            <label className="web-login-field">
              <span className="web-login-label">
                {t(
                  isManagementKeyMode
                    ? 'ui.webLogin.currentManagementKey'
                    : 'ui.webLogin.currentPassword',
                )}
              </span>
              <input
                type="password"
                className="web-login-input"
                autoComplete="current-password"
                disabled={saving}
                value={currentPassword}
                onChange={(e) => setCurrentPassword(e.target.value)}
              />
            </label>
            <label className="web-login-field">
              <span className="web-login-label">
                {t(
                  isManagementKeyMode
                    ? 'ui.webLogin.newManagementKey'
                    : 'ui.webLogin.newPassword',
                )}
              </span>
              <input
                type="password"
                className="web-login-input"
                autoComplete="new-password"
                disabled={saving}
                value={newPassword}
                onChange={(e) => setNewPassword(e.target.value)}
              />
            </label>
            <label className="web-login-field">
              <span className="web-login-label">
                {t(
                  isManagementKeyMode
                    ? 'ui.webLogin.confirmManagementKey'
                    : 'ui.webLogin.confirmPassword',
                )}
              </span>
              <input
                type="password"
                className="web-login-input"
                autoComplete="new-password"
                disabled={saving}
                value={confirmPassword}
                onChange={(e) => setConfirmPassword(e.target.value)}
              />
            </label>
            <div className="web-password-dialog-actions">
              <button
                type="button"
                className="secondary-button compact-button"
                disabled={saving}
                onClick={closeDialog}
              >
                {t('ui.webLogin.cancel')}
              </button>
              <button
                type="submit"
                className="primary-button compact-button"
                disabled={saving || !currentPassword || !newPassword || !confirmPassword}
              >
                {t(
                  saving
                    ? 'ui.webLogin.saving'
                    : isManagementKeyMode
                      ? 'ui.webLogin.saveKey'
                      : 'ui.webLogin.save',
                )}
              </button>
            </div>
          </form>
        </Dialog>
      ) : null}
    </>
  );
}
