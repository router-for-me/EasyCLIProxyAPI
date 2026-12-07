import { useState } from 'react';
import { LoaderCircle } from 'lucide-react';
import { MessageNotice } from '../appNotice';
import { Checkbox } from '../components/Checkbox';
import { Switch } from '../components/Switch';
import { useI18n } from '../i18n';
import { setCodexOpenaiProvider } from '../services/agents';
import { repairCodexSessionMetadata } from '../services/codexSessions';
import { CodexActionDialog, formatRepairNotice } from './CodexCatalogShared';

type Props = { enabled: boolean; disabled: boolean; onBusyChange: (busy: boolean) => void; onChanged: (enabled: boolean) => Promise<void> };

export function CodexProviderSwitch({ enabled, disabled, onBusyChange, onChanged }: Props) {
  const { t } = useI18n();
  const [target, setTarget] = useState<boolean | null>(null);
  const [syncSessions, setSyncSessions] = useState(false);
  const [saving, setSaving] = useState(false);
  const [notice, setNotice] = useState('');
  const [error, setError] = useState('');

  const apply = async () => {
    if (target === null || saving) return;
    const next = target;
    const provider = next ? 'openai' : 'cpa-gui';
    setSaving(true); onBusyChange(true); setNotice(''); setError('');
    let switched = false;
    try {
      await setCodexOpenaiProvider({ enabled: next });
      switched = true;
      const switchedText = t('agents.provider.switched', { provider });
      setNotice(switchedText);
      if (syncSessions) {
        try { setNotice(formatRepairNotice(t, await repairCodexSessionMetadata({ expectedProvider: provider }), switchedText)); }
        catch (cause) { setError(t('agents.provider.syncFailed', { error: String(cause) })); }
      }
    } catch (cause) {
      setError(String(cause).includes('CPA_CODEX_OAUTH_AUTH_UNSUPPORTED') ? t('agents.provider.oauthUnsupported') : String(cause));
    } finally {
      if (switched) {
        setTarget(null);
        try { await onChanged(next); } catch (cause) { setError((p) => [p, t('agents.provider.refreshFailed', { error: String(cause) })].filter(Boolean).join(' ')); }
      }
      setSaving(false); onBusyChange(false);
    }
  };

  return (
    <div className="agent-provider-identity">
      <label className="agent-provider-identity-label">
        <span>{t('agents.provider.label')}</span>
        <Switch checked={enabled} disabled={disabled || saving} onChange={(e) => { setTarget(e.currentTarget.checked); setSyncSessions(false); setError(''); setNotice(''); }} />
      </label>
      <p className="agent-model-hint">{t('agents.provider.hint')}</p>
      <MessageNotice message={notice} tone="info" />
      {target === null ? <MessageNotice message={error} tone="error" /> : null}
      {target !== null ? (
        <CodexActionDialog className="agent-restore-dialog" titleId="codex-provider-title" describedBy="codex-provider-description"
          title={t('agents.provider.title', { provider: target ? 'openai' : 'cpa-gui' })} busy={saving} confirmTone="primary"
          confirmLabel={<>{saving ? <LoaderCircle size={16} className="spin" /> : null}{t('common.confirm')}</>}
          onClose={() => setTarget(null)} onConfirm={() => void apply()}>
          <p id="codex-provider-description">{t('agents.provider.description')}</p>
          <Checkbox checked={syncSessions} disabled={saving} onChange={(e) => setSyncSessions(e.currentTarget.checked)} label={t('agents.provider.sync')} />
          <p className="agent-model-hint">{t('agents.provider.syncHint')}</p>
          <MessageNotice message={error} tone="error" />
        </CodexActionDialog>
      ) : null}
    </div>
  );
}
