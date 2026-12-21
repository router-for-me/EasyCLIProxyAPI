import { useState } from 'react';
import { FloatingNotice, useAppNotice } from '../appNotice';
import { useI18n } from '../i18n';
import { usePrivacyMask } from '../privacy';
import { authFileIdentities } from '../services/authFiles';
import { readString } from '../services/managementApi';
import { copyTextToClipboard } from '../services/clipboard';
import { getCredentialReauthSnapshot, type ActiveCredentialReauthSnapshot } from '../services/credentialReauth';
import type { AuthFile } from '../services/credentialSignIn';
import { NO_AUTO_OPEN_BROWSER_ID, openOAuthUrl, submitOAuthCallback } from '../services/oauth';
import { useRuntimeCapabilities } from '../services/platform';
import { OAuthLoginDialog } from './OAuthLoginDialog';
import { oauthProviders } from './oauthProviders';
import '../styles/providers-shared.css';

export function CredentialReauthDialog({ session, onCancel, onRestart }: {
  session: NonNullable<ActiveCredentialReauthSnapshot['session']>;
  onCancel: () => void;
  onRestart: (file: AuthFile) => Promise<void>;
}) {
  const { t } = useI18n();
  const privacy = usePrivacyMask();
  const feedback = useAppNotice();
  const { canOpenLocalBrowser } = useRuntimeCapabilities();
  const [callbackUrl, setCallbackUrl] = useState('');
  const [submitting, setSubmitting] = useState(false);
  const provider = oauthProviders.find(item => item.id === session.provider);
  if (!provider) return null;

  const { url, userCode, browser } = session;
  const email = readString(session.file, 'email');
  const account = email ? privacy.text(email, authFileIdentities(session.file)) : privacy.credentialName(session.file);
  const current = () => getCredentialReauthSnapshot().session === session;
  const copy = async (value: string | undefined, device = false) => {
    if (!value) return;
    try {
      await copyTextToClipboard(value);
      feedback.showNotice({ key: device ? 'oauth.deviceCodeCopied' : 'oauth.linkCopied' }, 'success');
    } catch {
      feedback.showNotice({ key: device ? 'oauth.deviceCodeCopyFailed' : 'oauth.linkCopyFailed' }, 'error');
    }
  };
  const submit = async () => {
    const redirectUrl = callbackUrl.trim();
    if (!redirectUrl || submitting || !current()) return;
    setSubmitting(true);
    try {
      await submitOAuthCallback({ provider: provider.id, redirectUrl });
      if (current()) {
        setCallbackUrl('');
        feedback.showNotice({ key: 'oauth.callbackSubmittedNotice' }, 'success');
      }
    } catch (error) {
      if (current()) feedback.showNotice(privacy.text(String(error)), 'error');
    } finally {
      if (current()) setSubmitting(false);
    }
  };

  return (
    <>
      <OAuthLoginDialog provider={provider} size="lg"
        subtitle={`${t('authFiles.signIn.action')} · ${account}`}
        state={{ status: 'waiting', polling: true, url, userCode, callbackUrl, callbackSubmitting: submitting }}
        canPickLocalBrowser={canOpenLocalBrowser} canSubmitCallback={Boolean(provider.supportsCallback)}
        onClose={onCancel}
        onRefresh={() => {
          if (!current() || submitting) return;
          setCallbackUrl('');
          feedback.clearNotice();
          onCancel();
          void onRestart(session.file);
        }}
        onOpenUrl={() => {
          if (url) void openOAuthUrl({ url, browser: browser === NO_AUTO_OPEN_BROWSER_ID ? 'default' : browser })
            .catch(error => feedback.showNotice(privacy.text(String(error)), 'error'));
        }}
        onCopyUrl={() => void copy(url)} onCopyDeviceCode={() => void copy(userCode, true)}
        onCallbackChange={setCallbackUrl} onSubmitCallback={() => void submit()} />
      <FloatingNotice key={feedback.revision} notice={feedback.notice} onDismiss={feedback.clearNotice} />
    </>
  );
}
