import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import { Check, ChevronRight, Copy, ExternalLink, LoaderCircle, LogIn, Plus, UserRound } from 'lucide-react';
import { Notice } from '../components/Notice';
import { PluginLogo } from '../components/ProviderLogo';
import { useI18n } from '../i18n';
import { groupOAuthAccountsByProvider, type OAuthAccountSummary } from '../services/authFiles';
import { copyTextToClipboard } from '../services/clipboard';
import { managementApi, responseList } from '../services/managementApi';
import { OAuthAccountPreview } from './OAuthAccountPreview';

export const errorMessage = (error: unknown): string => (error instanceof Error ? error.message : String(error));

export function useCopiedId(durationMs = 1500) {
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => () => { if (timerRef.current !== null) clearTimeout(timerRef.current); }, []);
  const copyId = useCallback(async (id: string) => {
    try { await copyTextToClipboard(id); } catch { /* ignore in non-secure/headless contexts */ }
    setCopiedId(id);
    if (timerRef.current !== null) clearTimeout(timerRef.current);
    timerRef.current = setTimeout(() => {
      setCopiedId(current => (current === id ? null : current));
      timerRef.current = null;
    }, durationMs);
  }, [durationMs]);
  return { copiedId, copyId };
}

export function useTagSelection(allTags: string[]) {
  const [selectedTags, setSelectedTags] = useState<string[]>([]);
  useEffect(() => {
    setSelectedTags(cur => {
      const kept = cur.filter(tag => allTags.includes(tag));
      return kept.length === cur.length ? cur : kept;
    });
  }, [allTags]);
  const toggleTag = useCallback((tag: string) => {
    setSelectedTags(cur => (cur.includes(tag) ? cur.filter(v => v !== tag) : [...cur, tag]));
  }, []);
  const clearTags = useCallback(() => setSelectedTags([]), []);
  return { selectedTags, setSelectedTags, toggleTag, clearTags };
}

export async function fetchOAuthAccounts(): Promise<Map<string, OAuthAccountSummary[]> | null> {
  try {
    return groupOAuthAccountsByProvider(responseList(await managementApi.get('/credentials'), 'files'));
  } catch {
    return null;
  }
}

export function PluginRestartNotice({
  message, buttonLabel, disabled, onRestart,
}: { message: string; buttonLabel: string; disabled?: boolean; onRestart: () => void }) {
  return (
    <Notice tone="info" icon={false} className="plugin-banner" action={
      <button type="button" className="secondary-button" disabled={disabled} onClick={onRestart}>{buttonLabel}</button>
    }>{message}</Notice>
  );
}

export function PluginStoreCard({
  id, name, logo, reloadKey, versionNode, description, author, license, tags, extraClassName, extraBody,
  copied, copyLabel, repoUrl, repoTitle, openRepoLabel, onCopy, onOpenRepo, actionSlot,
}: {
  id: string; name?: string; logo?: string; reloadKey?: number; versionNode?: ReactNode; description?: string;
  author?: string; license?: string; tags: string[]; extraClassName?: string; extraBody?: ReactNode;
  copied: boolean; copyLabel: string; repoUrl?: string; repoTitle?: string; openRepoLabel: string;
  onCopy: () => void; onOpenRepo: () => void; actionSlot: ReactNode;
}) {
  const { t } = useI18n();
  return (
    <article className={`surface-card ecpa-plugin-card${extraClassName ? ` ${extraClassName}` : ''}`} tabIndex={0}>
      <div className="ecpa-plugin-card-title">
        <span className="ecpa-plugin-icon"><PluginLogo src={logo} size={23} className="plugin-logo" reloadKey={reloadKey} /></span>
        <div><h2>{name || id}</h2><code title={id}>{id}</code></div>
        {versionNode}
      </div>
      {description ? <p className="ecpa-plugin-description">{description}</p> : null}
      {(author || license) ? <p className="ecpa-plugin-meta">
        {author ? <span>{t('ecpaPlugins.author', { author })}</span> : null}
        {license ? <span>{t('ecpaPlugins.license', { license })}</span> : null}
      </p> : null}
      {tags.length > 0 ? <div className="ecpa-plugin-card-tags">{tags.map(tag => <span key={tag} className="ecpa-plugin-card-tag">{tag}</span>)}</div> : null}
      {extraBody}
      <div className="ecpa-plugin-card-actions">
        <button type="button" className={`secondary-button compact-button${copied ? ' copied' : ''}`} onClick={onCopy}>
          {copied ? <Check size={15} aria-hidden="true" /> : <Copy size={15} aria-hidden="true" />}{copyLabel}
        </button>
        <button type="button" className="secondary-button compact-button ecpa-repo-button" disabled={!repoUrl} title={repoTitle} onClick={onOpenRepo}>
          <ExternalLink size={15} aria-hidden="true" />{openRepoLabel}
        </button>
        <span className="ecpa-plugin-action-slot">{actionSlot}</span>
      </div>
    </article>
  );
}

export function OAuthProviderCard({
  title, icon, accounts, providerAccounts, providerName, isWaiting, authorized,
  actionDisabled, actionTitle, actionHasPopup, actionLoading, actionLabel, actionIsAdd, onAction, onOpenAccounts,
}: {
  title: string; icon: ReactNode; accounts: Map<string, OAuthAccountSummary[]> | null; providerAccounts: OAuthAccountSummary[];
  providerName: string; isWaiting?: boolean; authorized?: boolean; actionDisabled?: boolean; actionTitle?: string;
  actionHasPopup?: boolean; actionLoading?: boolean; actionLabel: string; actionIsAdd: boolean;
  onAction: () => void; onOpenAccounts?: () => void;
}) {
  const { t } = useI18n();
  const hasAccounts = providerAccounts.length > 0;
  const LoginIcon = actionIsAdd ? Plus : LogIn;
  return (
    <section className={`panel surface-panel oauth-card${isWaiting ? ' is-waiting' : ''}${hasAccounts ? ' has-body' : ''}`}>
      <div className="oauth-card-head">
        <div className="provider-title-row">
          <div className="oauth-provider-icon">{icon}</div>
          <div className="oauth-provider-meta">
            <h2 title={title}>{title}</h2>
            {accounts === null ? null : hasAccounts ? (
              <button type="button" className="oauth-account-count has-accounts" onClick={onOpenAccounts} disabled={!onOpenAccounts}
                title={t('oauth.accounts.view', { provider: providerName })}>
                <UserRound size={12} aria-hidden="true" />
                {providerAccounts.length === 1 ? t('oauth.accounts.one') : t('oauth.accounts.count', { count: providerAccounts.length })}
                {onOpenAccounts ? <ChevronRight size={12} aria-hidden="true" /> : null}
              </button>
            ) : authorized ? (
              <span className="state-pill success">{t('oauth.status.completed')}</span>
            ) : (
              <span className="oauth-account-count">{t('oauth.accounts.none')}</span>
            )}
          </div>
        </div>
        <div className="button-row management-card-actions">
          <button type="button" className="primary-button compact-button" disabled={actionDisabled}
            aria-haspopup={actionHasPopup ? 'dialog' : undefined} title={actionTitle} onClick={onAction}>
            {actionLoading ? <LoaderCircle size={15} className="spin" aria-hidden="true" /> : <LoginIcon size={15} aria-hidden="true" />}
            {actionLabel}
          </button>
        </div>
      </div>
      {hasAccounts ? (
        <div className="oauth-card-body">
          <OAuthAccountPreview accounts={providerAccounts} providerName={providerName} onOpenAuthFiles={onOpenAccounts} />
        </div>
      ) : null}
    </section>
  );
}
