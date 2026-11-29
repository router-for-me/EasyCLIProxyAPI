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
  const [password, setPassword] = useState('');
  const [visible, setVisible] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState('');

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    if (!password.trim()) {
      setError(t('ui.webLogin.emptyPassword'));
      return;
    }
    setSubmitting(true);
    setError('');
    try {
      await webAuth.login(password);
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
              {t('ui.webLogin.subtitle')}
              {version ? ` · v${version}` : ''}
            </p>
          </div>
        </div>

        {error ? <Notice tone="error">{error}</Notice> : null}

        <form className="web-login-form" onSubmit={(e) => void handleSubmit(e)}>
          <label className="web-login-field">
            <span className="web-login-label">{t('ui.webLogin.passwordLabel')}</span>
            <span className="web-login-input-wrap">
              <input
                type={visible ? 'text' : 'password'}
                className="web-login-input"
                autoComplete="current-password"
                autoFocus
                disabled={submitting}
                placeholder={t('ui.webLogin.passwordPlaceholder')}
                value={password}
                onChange={(event) => setPassword(event.target.value)}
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

          <button
            type="submit"
            className="primary-button web-login-submit"
            disabled={submitting}
          >
            <Lock size={15} aria-hidden="true" />
            <span>{t(submitting ? 'ui.webLogin.signingIn' : 'ui.webLogin.signIn')}</span>
          </button>
        </form>

        <p className="web-login-hint">{t('ui.webLogin.firstRunHint')}</p>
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
    if (newPassword.length < 8) {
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
      setSuccess(t('ui.webLogin.updated'));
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
        aria-label={t('ui.webLogin.changePassword')}
        title={isRailMode ? undefined : t('ui.webLogin.changePassword')}
        onClick={() => setPasswordDialogOpen(true)}
        {...(railTooltipHandlers ? railTooltipHandlers('footer-web-password', t('ui.webLogin.changePassword')) : {})}
      >
        <KeyRound size={14} strokeWidth={1.75} aria-hidden="true" />
        <span>{t('ui.webLogin.changePassword')}</span>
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
          className="web-password-dialog"
          labelledBy="web-password-dialog-title"
          onClose={closeDialog}
          closeDisabled={saving}
        >
          <h2 id="web-password-dialog-title" className="web-login-title">
            {t('ui.webLogin.changePassword')}
          </h2>
          {error ? <Notice tone="error">{error}</Notice> : null}
          {success ? <Notice tone="success">{success}</Notice> : null}
          <form className="web-login-form" onSubmit={(e) => void handleSavePassword(e)}>
            <label className="web-login-field">
              <span className="web-login-label">{t('ui.webLogin.currentPassword')}</span>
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
              <span className="web-login-label">{t('ui.webLogin.newPassword')}</span>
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
              <span className="web-login-label">{t('ui.webLogin.confirmPassword')}</span>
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
                className="secondary-button"
                disabled={saving}
                onClick={closeDialog}
              >
                {t('ui.webLogin.cancel')}
              </button>
              <button type="submit" className="primary-button" disabled={saving}>
                {t(saving ? 'ui.webLogin.saving' : 'ui.webLogin.save')}
              </button>
            </div>
          </form>
        </Dialog>
      ) : null}
    </>
  );
}
