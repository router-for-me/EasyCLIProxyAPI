import { useId, useRef } from 'react';
import {
  Check,
  CircleAlert,
  CircleCheck,
  Copy,
  ExternalLink,
  LoaderCircle,
  Plus,
  RefreshCw,
  X,
} from 'lucide-react';
import { Dialog, type DialogSize } from '../components/Dialog';
import { Notice } from '../components/Notice';
import { useI18n } from '../i18n';
import type { MessageKey } from '../i18n/resources';
import { usePrivacyMask } from '../privacy';
import './PluginOAuthDialog.css';

export type OAuthDialogProviderMeta = {
  id: string;
  name: string;
  icon: string;
  monochrome?: boolean;
  devinLogo?: boolean;
};

export type OAuthDialogState = {
  url?: string;
  userCode?: string;
  status: 'idle' | 'waiting' | 'success' | 'error';
  error?: string;
  polling?: boolean;
  refreshing?: boolean;
  callbackUrl?: string;
  callbackSubmitting?: boolean;
};

export function OAuthLoginDialog({
  provider,
  subtitle,
  size,
  state,
  canPickLocalBrowser,
  canSubmitCallback,
  flowHintKey,
  browsersLoading = false,
  onClose,
  onRefresh,
  onOpenUrl,
  onCopyUrl,
  onCopyDeviceCode,
  onCallbackChange,
  onSubmitCallback,
}: {
  provider: OAuthDialogProviderMeta;
  subtitle?: string;
  size?: DialogSize;
  state: OAuthDialogState;
  canPickLocalBrowser: boolean;
  canSubmitCallback: boolean;
  flowHintKey?: MessageKey;
  browsersLoading?: boolean;
  onClose: () => void;
  onRefresh: () => void;
  onOpenUrl: () => void;
  onCopyUrl: () => void;
  onCopyDeviceCode: () => void;
  onCallbackChange: (value: string) => void;
  onSubmitCallback: () => void;
}) {
  const { t } = useI18n();
  const privacy = usePrivacyMask();
  const id = useId();
  const callbackInput = useRef<HTMLInputElement>(null);
  const isStarting = Boolean(state.refreshing) || (Boolean(state.polling) && !state.url);
  const isWaiting = Boolean(state.polling) && Boolean(state.url);
  const isSuccess = state.status === 'success';
  const isError = state.status === 'error';
  const refreshDisabled = Boolean(state.refreshing || state.callbackSubmitting) || browsersLoading;
  const callbackPlaceholderKey: MessageKey =
    provider.id === 'xai' ? 'oauth.xaiCallbackPlaceholder' : 'oauth.callbackPlaceholder';

  return (
    <Dialog
      className="config-dialog plugin-oauth-dialog oauth-login-dialog"
      size={size}
      labelledBy={`${id}-title`}
      onClose={onClose}
      dismissOnBackdrop
    >
      <header className="config-dialog-heading">
        <div className="oauth-login-dialog-title">
          <div className="oauth-provider-icon">
            <img
              src={provider.icon}
              alt=""
              className={provider.devinLogo ? 'provider-logo devin-logo' : 'provider-logo'}
              data-monochrome={provider.monochrome ? 'true' : undefined}
            />
          </div>
          <div>
            <h2 id={`${id}-title`}>{provider.name}</h2>
            <p>{subtitle ?? t('oauth.title')}</p>
          </div>
        </div>
        <button
          type="button"
          className="icon-button quiet"
          onClick={onClose}
          aria-label={t('common.close')}
        >
          <X size={18} aria-hidden="true" />
        </button>
      </header>

      <div className="plugin-oauth-body">
        {isStarting ? (
          <Notice tone="info" className="plugin-oauth-status" icon={<LoaderCircle size={18} className="spin" />}>
            {t('oauth.dialog.starting')}
          </Notice>
        ) : isWaiting ? (
          <Notice tone="info" className="plugin-oauth-status" icon={<LoaderCircle size={18} className="spin" />}>
            {t('oauth.flow.waiting')}
          </Notice>
        ) : isSuccess ? (
          <Notice tone="success" className="plugin-oauth-status" icon={<CircleCheck size={18} />}>
            {t('oauth.flow.success')}
          </Notice>
        ) : isError ? (
          <Notice tone="error" className="plugin-oauth-status" icon={<CircleAlert size={18} />}>
            {t('oauth.flow.error', { error: privacy.text(state.error || t('oauth.authFailed')) })}
          </Notice>
        ) : null}

        {flowHintKey && !isSuccess ? (
          <p className="oauth-hint">{t(flowHintKey)}</p>
        ) : null}

        {!canPickLocalBrowser && !isSuccess ? (
          <p className="oauth-hint">{t('oauth.dialog.headlessHint')}</p>
        ) : null}

        {state.url && !isSuccess ? (
          <div className="oauth-auth-url-box surface-sunken">
            <div className="oauth-auth-url-label">{t('oauth.authorizationLink')}</div>
            <div className="oauth-auth-url-value" title={state.url}>{state.url}</div>
            <div className="plugin-oauth-link-actions">
              <button type="button" className="primary-button compact-button" onClick={onOpenUrl}>
                <ExternalLink size={15} aria-hidden="true" />
                {t('oauth.openLink')}
              </button>
              <button type="button" className="secondary-button compact-button" onClick={onCopyUrl}>
                <Copy size={15} aria-hidden="true" />
                {t('oauth.copyLink')}
              </button>
              <button
                type="button"
                className="secondary-button compact-button"
                disabled={refreshDisabled}
                onClick={onRefresh}
              >
                <RefreshCw size={15} className={state.refreshing ? 'spin' : undefined} aria-hidden="true" />
                {state.refreshing ? t('oauth.refreshingLink') : t('oauth.refreshLink')}
              </button>
            </div>
          </div>
        ) : null}

        {state.userCode && !isSuccess ? (
          <div className="plugin-oauth-code surface-frame surface-muted">
            <span>{t('oauth.deviceCodeLabel')}</span>
            <strong>{state.userCode}</strong>
            <button type="button" className="secondary-button compact-button" onClick={onCopyDeviceCode}>
              <Copy size={15} aria-hidden="true" />
              {t('oauth.copyDeviceCode')}
            </button>
          </div>
        ) : null}

        {canSubmitCallback && state.url && !isSuccess ? (
          <form
            onSubmit={(event) => {
              event.preventDefault();
              if (state.callbackSubmitting || !state.callbackUrl?.trim()) return;
              callbackInput.current?.focus();
              onSubmitCallback();
            }}
            noValidate
          >
            <div className="plugin-oauth-field">
              <label htmlFor={`${id}-callback`}>{t('oauth.callbackLabel')}</label>
              <div className="oauth-callback-row">
                <input
                  ref={callbackInput}
                  id={`${id}-callback`}
                  type="url"
                  value={state.callbackUrl ?? ''}
                  readOnly={Boolean(state.callbackSubmitting)}
                  autoComplete="off"
                  spellCheck={false}
                  onChange={(event) => onCallbackChange(event.currentTarget.value)}
                  placeholder={t(callbackPlaceholderKey)}
                />
                <button
                  type="submit"
                  className="secondary-button compact-button"
                  disabled={Boolean(state.callbackSubmitting) || !(state.callbackUrl ?? '').trim()}
                >
                  {state.callbackSubmitting
                    ? <LoaderCircle size={15} className="spin" aria-hidden="true" />
                    : <Check size={15} aria-hidden="true" />}
                  {t('oauth.submitCallback')}
                </button>
              </div>
            </div>
          </form>
        ) : null}
      </div>

      <footer className="plugin-oauth-footer">
        <button type="button" className="secondary-button compact-button" onClick={onClose}>
          {t(isWaiting || isStarting ? 'common.cancel' : 'common.close')}
        </button>
        {isSuccess ? (
          <button
            type="button"
            className="primary-button compact-button"
            disabled={refreshDisabled}
            onClick={onRefresh}
          >
            <Plus size={15} aria-hidden="true" />
            {t('oauth.loginAnother')}
          </button>
        ) : (!state.url && !isStarting) ? (
          <button
            type="button"
            className="primary-button compact-button"
            disabled={refreshDisabled}
            onClick={onRefresh}
          >
            <RefreshCw size={15} className={state.refreshing ? 'spin' : undefined} aria-hidden="true" />
            {state.refreshing ? t('oauth.refreshingLink') : t('oauth.refreshLink')}
          </button>
        ) : null}
      </footer>
    </Dialog>
  );
}
