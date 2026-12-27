import { useState, type FormEvent } from 'react';
import { Eye, EyeOff, KeyRound, Lock, LogOut } from 'lucide-react';
import { Checkbox } from './Checkbox';
import appLogo from '../assets/logo.jpg';
import { useI18n } from '../i18n';
import type { MessageKey } from '../i18n/resources';
import { isWebUi, useWebAuthStatus, webAuth } from '../services/platform';
import { Dialog } from './Dialog';
import { Notice } from './Notice';
import './WebLoginScreen.css';

function authErrorMessage(cause: unknown, t: ReturnType<typeof useI18n>['t']): string {
  const message = cause instanceof Error ? cause.message : String(cause);
  if (message === 'Invalid password') return t('ui.webLogin.invalidPassword');
  if (message === 'Current password is incorrect') return t('ui.webLogin.incorrectCurrent');
  const cooldown = /^Too many failed login attempts\. Try again in (\d+) seconds\.$/.exec(message);
  return cooldown ? t('ui.webLogin.retryAfter', { seconds: cooldown[1] }) : message;
}

export function WebLoginScreen({ version }: { version?: string }) {
  const { t } = useI18n();
  const [password, setPassword] = useState('');
  const [remember, setRemember] = useState(false);
  const [visible, setVisible] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState('');

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    if (!password.trim()) { setError(t('ui.webLogin.emptyPassword')); return; }
    setSubmitting(true); setError('');
    try {
      await webAuth.login(password, remember);
      setPassword('');
    } catch (cause) {
      setError(authErrorMessage(cause, t));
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
            <p className="web-login-subtitle">{t('ui.webLogin.subtitle')}{version ? ` · v${version}` : ''}</p>
          </div>
        </div>
        {error ? <Notice tone="error">{error}</Notice> : null}
        <form className="web-login-form" onSubmit={(e) => void handleSubmit(e)}>
          <label className="web-login-field">
            <span className="web-login-label">{t('ui.webLogin.passwordLabel')}</span>
            <span className="web-login-input-wrap">
              <input type={visible ? 'text' : 'password'} className="web-login-input" autoComplete="current-password" autoFocus
                disabled={submitting} placeholder={t('ui.webLogin.passwordPlaceholder')} value={password}
                onChange={(e) => { setPassword(e.target.value); setError(''); }} />
              <button type="button" className="icon-button quiet ghost tiny-button web-login-toggle-visibility"
                aria-label={t(visible ? 'ui.webLogin.hidePassword' : 'ui.webLogin.showPassword')} onClick={() => setVisible((v) => !v)}>
                {visible ? <EyeOff size={15} aria-hidden="true" /> : <Eye size={15} aria-hidden="true" />}
              </button>
            </span>
          </label>
          <label className="web-login-remember">
            <Checkbox checked={remember} disabled={submitting} onChange={(e) => setRemember(e.currentTarget.checked)} />
            <span>{t('ui.webLogin.rememberMe')}</span>
          </label>
          <button type="submit" className="primary-button web-login-submit" disabled={submitting}>
            <Lock size={15} aria-hidden="true" />
            <span>{t(submitting ? 'ui.webLogin.signingIn' : 'ui.webLogin.signIn')}</span>
          </button>
        </form>
        <p className="web-login-hint">{t('ui.webLogin.firstRunHint')}</p>
      </div>
    </div>
  );
}

const PASSWORD_FIELDS: ReadonlyArray<{ key: 'current' | 'next' | 'confirm'; label: MessageKey; autoComplete: string }> = [
  { key: 'current', label: 'ui.webLogin.currentPassword', autoComplete: 'current-password' },
  { key: 'next', label: 'ui.webLogin.newPassword', autoComplete: 'new-password' },
  { key: 'confirm', label: 'ui.webLogin.confirmPassword', autoComplete: 'new-password' },
];

export function WebAccountControls({ isRailMode = false, railTooltipHandlers }: {
  isRailMode?: boolean;
  railTooltipHandlers?: (targetId: string, label: string, meta?: string) => Record<string, unknown>;
} = {}) {
  const { t } = useI18n();
  const auth = useWebAuthStatus();
  const [passwordDialogOpen, setPasswordDialogOpen] = useState(false);
  const [fields, setFields] = useState({ current: '', next: '', confirm: '' });
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const [success, setSuccess] = useState('');

  if (!isWebUi() || !auth.authRequired) return null;

  const changeLabel = t('ui.webLogin.changePassword');
  const logoutLabel = t('ui.webLogin.logout');
  const closeDialog = () => {
    setPasswordDialogOpen(false);
    setFields({ current: '', next: '', confirm: '' });
    setError(''); setSuccess('');
  };

  const handleSavePassword = async (event: FormEvent) => {
    event.preventDefault();
    setError(''); setSuccess('');
    if (fields.next.trim().length < 8) { setError(t('ui.webLogin.tooShort')); return; }
    if (fields.next !== fields.confirm) { setError(t('ui.webLogin.mismatch')); return; }
    setSaving(true);
    try {
      await webAuth.changePassword(fields.current, fields.next);
      setSuccess(t('ui.webLogin.updated'));
      setFields({ current: '', next: '', confirm: '' });
    } catch (cause) {
      setError(authErrorMessage(cause, t));
    } finally {
      setSaving(false);
    }
  };

  return (
    <>
      <button type="button" className="sidebar-link" aria-label={changeLabel} title={isRailMode ? undefined : changeLabel}
        onClick={() => setPasswordDialogOpen(true)} {...(railTooltipHandlers?.('footer-web-password', changeLabel) ?? {})}>
        <KeyRound size={14} strokeWidth={1.75} aria-hidden="true" /><span>{changeLabel}</span>
      </button>
      <button type="button" className="sidebar-link" aria-label={logoutLabel} title={isRailMode ? undefined : logoutLabel}
        onClick={() => void webAuth.logout()} {...(railTooltipHandlers?.('footer-web-logout', logoutLabel) ?? {})}>
        <LogOut size={14} strokeWidth={1.75} aria-hidden="true" /><span>{logoutLabel}</span>
      </button>
      {passwordDialogOpen ? (
        <Dialog className="config-dialog web-password-dialog" size="sm" title={changeLabel} onClose={closeDialog} closeDisabled={saving}>
          {error ? <Notice tone="error">{error}</Notice> : null}
          {success ? <Notice tone="success">{success}</Notice> : null}
          <form className="web-login-form" onSubmit={(e) => void handleSavePassword(e)}>
            {PASSWORD_FIELDS.map(({ key, label, autoComplete }) => (
              <label key={key} className="web-login-field">
                <span className="web-login-label">{t(label)}</span>
                <input type="password" className="web-login-input" autoComplete={autoComplete} disabled={saving}
                  value={fields[key]} onChange={(e) => setFields((prev) => ({ ...prev, [key]: e.target.value }))} />
              </label>
            ))}
            <div className="web-password-dialog-actions">
              <button type="button" className="secondary-button compact-button" disabled={saving} onClick={closeDialog}>{t('ui.webLogin.cancel')}</button>
              <button type="submit" className="primary-button compact-button" disabled={saving || !fields.current || !fields.next || !fields.confirm}>
                {t(saving ? 'ui.webLogin.saving' : 'ui.webLogin.save')}
              </button>
            </div>
          </form>
        </Dialog>
      ) : null}
    </>
  );
}
