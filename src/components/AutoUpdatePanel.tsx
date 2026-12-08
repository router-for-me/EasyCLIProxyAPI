import { useEffect, useId, useRef, useState } from 'react';
import { useI18n } from '../i18n';
import { InlineNotice } from '../appNotice';
import { Switch } from './Switch';
import { Checkbox } from './Checkbox';
import { useRuntimeCapabilities } from '../services/platform';
import { pollWhileActive } from '../services/windowActivity';
import {
  getAutoUpdateStatus, saveAutoUpdateSettings, retryAutoUpdate,
  validateAutoUpdateSettings, type AutoUpdateSettings, type AutoUpdateStatus,
} from '../services/autoUpdate';
import './AutoUpdatePanel.css';

type AutoUpdatePanelProps = { embedded?: boolean; hostOnly?: boolean; appUnavailableHint?: string };

export function AutoUpdatePanel({ embedded = false, hostOnly = false, appUnavailableHint }: AutoUpdatePanelProps = {}) {
  const { t } = useI18n();
  const isWebUiMode = useRuntimeCapabilities().mode === 'webui';
  const [status, setStatus] = useState<AutoUpdateStatus | null>(null);
  const [draft, setDraft] = useState<AutoUpdateSettings | null>(null);
  const [error, setError] = useState('');
  const [readError, setReadError] = useState('');
  const [saving, setSaving] = useState(false);
  const switchId = useId();
  const revision = useRef(0);
  const mounted = useRef(false);
  const mutating = useRef(false);

  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; ++revision.current; };
  }, []);

  useEffect(() => {
    if (hostOnly) return;
    let pending = false;
    const stop = pollWhileActive(() => {
      if (pending || mutating.current) return;
      pending = true;
      const epoch = revision.current;
      void getAutoUpdateStatus().then((result) => {
        if (!mounted.current || epoch !== revision.current) return;
        setStatus(result); setReadError(''); setDraft((c) => c ?? result.settings);
      }).catch((e) => { if (mounted.current && epoch === revision.current) setReadError(String(e)); })
        .finally(() => { pending = false; });
    }, 5000);
    return () => { ++revision.current; stop(); };
  }, [hostOnly]);

  const action = async (operation: () => Promise<AutoUpdateStatus>, replaceDraft = false) => {
    ++revision.current; mutating.current = true; setSaving(true); setError('');
    try {
      const result = await operation();
      if (mounted.current) { setStatus(result); if (replaceDraft) setDraft(result.settings); }
    } catch (e) { if (mounted.current) setError(String(e)); }
    finally { mutating.current = false; ++revision.current; if (mounted.current) setSaving(false); }
  };

  const save = () => {
    if (!draft) return;
    const invalid = validateAutoUpdateSettings(draft);
    if (invalid) { setError(t(invalid)); return; }
    void action(() => saveAutoUpdateSettings(draft), true);
  };
  const change = (patch: Partial<AutoUpdateSettings>) => setDraft((c) => (c ? { ...c, ...patch } : c));
  const dirty = Boolean(draft && status?.settings && (
    draft.enabled !== status.settings.enabled || draft.updateApp !== status.settings.updateApp || draft.updateCore !== status.settings.updateCore
  ));
  const disabled = Boolean(saving || !draft || status?.phase === 'installing');

  return (
    <section className={`auto-update-panel${embedded ? ' auto-update-panel-inset' : ' surface-panel'}`} aria-label={t('autoUpdate.title')}>
      <div className="auto-update-row">
        <label className="auto-update-title" htmlFor={switchId}>{t('autoUpdate.title')}</label>
        <Switch id={switchId} size="sm" checked={draft?.enabled ?? false} onChange={(e) => change({ enabled: e.target.checked })}
          aria-label={t('autoUpdate.enabled')} title={t('autoUpdate.enabled')} disabled={disabled} />
        {draft?.enabled ? (
          <fieldset disabled={disabled} className="auto-update-fields">
            <legend className="sr-only">{t('autoUpdate.settings')}</legend>
            <div className="auto-update-targets">
              <Checkbox inputClassName="auto-update-checkbox" checked={draft.updateApp} onChange={(e) => change({ updateApp: e.target.checked })} label={t('autoUpdate.app')} />
              <Checkbox inputClassName="auto-update-checkbox" checked={draft.updateCore} onChange={(e) => change({ updateCore: e.target.checked })} label={t('autoUpdate.core')} />
            </div>
          </fieldset>
        ) : null}
        {status?.phase === 'failed' && draft?.enabled ? (
          <button type="button" className="link-button" disabled={disabled} onClick={() => void action(retryAutoUpdate)}>{t('autoUpdate.retry')}</button>
        ) : null}
        {dirty ? (
          <div className="auto-update-actions">
            <button type="button" className="primary-button compact-button" disabled={disabled} onClick={save}>{t('common.save')}</button>
          </div>
        ) : null}
      </div>
      <p className="auto-update-note">{appUnavailableHint || t(isWebUiMode ? 'autoUpdate.hintWebui' : 'autoUpdate.hint')}</p>
      <InlineNotice notice={error || readError ? { owner: 'auto-update-settings', message: error || readError, tone: 'error' } : null} onDismiss={() => { setError(''); setReadError(''); }} />
      {draft && status?.settings.enabled ? (
        <div className="auto-update-status" aria-live="polite">
          <strong>{t(`autoUpdate.phase.${status.phase}`)}</strong>
          {status.version ? <span>{t(status.target === 'core' ? 'autoUpdate.core' : 'autoUpdate.app')} {status.version}</span> : null}
        </div>
      ) : null}
      <InlineNotice notice={status?.error ? { owner: 'auto-update-status', message: status.error, tone: 'error' } : null} />
    </section>
  );
}
