import { useCallback, useEffect, useMemo, useState } from 'react';
import { MessageNotice } from '../appNotice';
import { AgentModelPicker } from '../components/AgentModelPicker';
import { useI18n } from '../i18n';
import { getCodexModelCatalogEditor, saveCodexModelCatalogEditor, type CodexCatalogEditorSnapshot } from '../services/codexModelCatalog';
import { useDialogStatus } from './CodexCatalogShared';

export function CodexApprovalModelControl({ disabled, onBusyChange }: { disabled: boolean; onBusyChange: (busy: boolean) => void }) {
  const { t } = useI18n();
  const { loading, saving, error, notice, setLoading, setSaving, setError, setNotice, clear } = useDialogStatus();
  const [snapshot, setSnapshot] = useState<CodexCatalogEditorSnapshot | null>(null);
  const [value, setValue] = useState('');

  const load = useCallback(async () => {
    setLoading(true); clear();
    try { const next = await getCodexModelCatalogEditor(); setSnapshot(next); setValue(next.defaultAutoReviewModel ?? ''); }
    catch (cause) { setError(String(cause)); } finally { setLoading(false); }
  }, [clear, setError, setLoading]);
  useEffect(() => { void load(); }, [load]);

  const save = async () => {
    if (!snapshot || disabled || saving || loading) return;
    setSaving(true); onBusyChange(true); clear();
    try {
      const res = await saveCodexModelCatalogEditor({ request: { revision: snapshot.revision, models: snapshot.models.map(({ slug, configuration }) => ({ slug, configuration })), review_model: { model: value || null } } });
      setSnapshot(res.snapshot); setValue(res.snapshot.defaultAutoReviewModel ?? '');
      if (res.synchronizationError) setError(res.synchronizationError); else setNotice(t('agents.catalog.saved'));
    } catch (cause) { setError(String(cause).includes('CODEX_MODEL_CATALOG_CHANGED') ? t('agents.catalog.changed') : String(cause)); }
    finally { setSaving(false); onBusyChange(false); }
  };

  const models = useMemo(() => snapshot?.models.map(({ slug }) => ({ name: slug })) ?? [], [snapshot]);
  const locked = disabled || saving || loading || !snapshot;
  return (
    <div className="agent-approval-model">
      <h3>{t('agents.approvalModel.label')}</h3>
      <p>{t('agents.approvalModel.hint')}</p>
      <div className="agent-approval-model-actions">
        <AgentModelPicker models={models} value={value} loading={loading} disabled={locked} preserveValue emptyOption={t('agents.approvalModel.default')} onChange={(n) => { setValue(n); setNotice(''); }} onRefresh={() => void load()} />
        <button type="button" className="secondary-button" onClick={() => void save()} disabled={locked || value === (snapshot?.defaultAutoReviewModel ?? '')}>{t('agents.approvalModel.save')}</button>
      </div>
      {snapshot && value && !models.some((m) => m.name === value) ? <p className="agent-model-hint">{t('agents.approvalModel.missing')}</p> : null}
      {!snapshot && !loading ? <button type="button" className="secondary-button ghost" disabled={disabled || saving} onClick={() => void load()}>{t('common.refresh')}</button> : null}
      <MessageNotice message={error} /><MessageNotice message={notice} tone="success" />
    </div>
  );
}
