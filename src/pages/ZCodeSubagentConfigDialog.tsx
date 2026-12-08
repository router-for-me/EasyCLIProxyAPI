import { memo, useCallback, useEffect, useMemo, useState, type CSSProperties } from 'react';
import { CircleAlert, FileText, LoaderCircle, RotateCw, Users, X } from 'lucide-react';
import { MessageNotice } from '../appNotice';
import { Dialog } from '../components/Dialog';
import { EmptyState } from '../components/EmptyState';
import { Select } from '../components/Select';
import { useI18n } from '../i18n';
import { getAgentModels } from '../services/agents';
import type { ModelOption } from '../services/modelService';
import { getZCodeSubagentConfig, saveZCodeSubagentConfig, type ZCodeSubagentConfigSnapshot, type ZCodeSubagentItem } from '../services/zcodeSubagent';
import { useDialogStatus } from './CodexCatalogShared';

const THOUGHT_LEVELS = [['', '继承默认 (inherit)'], ['disabled', '关闭思考 (disabled)'], ['low', '低思考 (low)'], ['medium', '中思考 (medium)'], ['high', '高思考 (high)'], ['max', '最高思考 (max)']] as const;
const B = '1px solid var(--border-color, #e5e7eb)';
const CARD: CSSProperties = { borderRadius: 8, border: B, background: 'var(--color-surface, #ffffff)' };
const COL = (gap: number): CSSProperties => ({ display: 'flex', flexDirection: 'column', gap });
const ROW = (gap: number, justify?: CSSProperties['justifyContent']): CSSProperties => ({ display: 'flex', alignItems: 'center', gap, ...(justify ? { justifyContent: justify } : {}) });
const S: Record<string, CSSProperties> = {
  header: { display: 'flex', alignItems: 'flex-start', justifyContent: 'space-between', gap: 16, paddingBottom: 12, borderBottom: B, flexShrink: 0 },
  title: { margin: 0, fontSize: 17, display: 'flex', alignItems: 'center', gap: 8, whiteSpace: 'normal' },
  desc: { margin: '6px 0 0', fontSize: 13, color: 'var(--color-text-tertiary, #6b7280)', lineHeight: 1.4, whiteSpace: 'normal' },
  body: { ...COL(16), flex: 1, overflowY: 'auto', overflowX: 'hidden', minHeight: 0, padding: '16px 2px 8px' },
  defaults: { ...CARD, padding: 16, display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 16 },
  rowCard: { ...CARD, ...COL(10), padding: '12px 16px' },
  field: { ...COL(6), fontSize: 13 },
  search: { fontSize: 12, padding: '5px 10px', width: 180, borderRadius: 4, border: '1px solid var(--border-color, #d1d5db)' },
  tag: { fontSize: 11, opacity: 0.75, background: 'var(--tag-bg, #f3f4f6)', padding: '1px 6px', borderRadius: 3 },
  subDesc: { margin: '4px 0 0', fontSize: 12, opacity: 0.7, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' },
  prompt: { ...COL(6), paddingTop: 8, borderTop: '1px dashed var(--border-color, #e5e7eb)' },
  footer: { display: 'flex', justifyContent: 'flex-end', gap: 10, paddingTop: 14, borderTop: B, flexShrink: 0 },
};

const SubagentRow = memo(function SubagentRow({
  sub, models, saving, promptOpen, onTogglePrompt, onPatch,
}: { sub: ZCodeSubagentItem; models: ModelOption[]; saving: boolean; promptOpen: boolean; onTogglePrompt: (p: string) => void; onPatch: (p: string, patch: Partial<ZCodeSubagentItem>) => void }) {
  const { t } = useI18n();
  const cleanModel = sub.model && sub.model !== 'inherit' ? sub.model.replace(/^cpa-gui\//, '') : '';
  return (
    <div className="surface-section" style={S.rowCard}>
      <div style={ROW(14, 'space-between')}>
        <div style={{ flex: 1, minWidth: 0 }}>
          <div style={ROW(8)}><strong style={{ fontSize: 13 }}>{sub.name}</strong>{sub.tools.length > 0 ? <span style={S.tag}>[{sub.tools.slice(0, 3).join(', ')}{sub.tools.length > 3 ? '...' : ''}]</span> : null}</div>
          {sub.description ? <p style={S.subDesc} title={sub.description}>{sub.description}</p> : null}
        </div>
        <div style={{ ...ROW(8), flexShrink: 0 }}>
          <button type="button" className="secondary-button small-button" onClick={() => onTogglePrompt(sub.filePath)} disabled={saving}><FileText size={13} />{t(promptOpen ? 'agents.zcode.subagents.hidePrompt' : 'agents.zcode.subagents.editPrompt')}</button>
          <Select value={cleanModel} style={{ minWidth: 150, fontSize: 12 }} onChange={(e) => onPatch(sub.filePath, { model: e.currentTarget.value ? `cpa-gui/${e.currentTarget.value}` : null })}><option value="">继承默认</option>{models.map((m) => <option key={m.name} value={m.name}>{m.name}</option>)}</Select>
          <Select value={sub.thoughtLevel && sub.thoughtLevel !== 'inherit' ? sub.thoughtLevel : ''} style={{ minWidth: 105, fontSize: 12 }} onChange={(e) => onPatch(sub.filePath, { thoughtLevel: e.currentTarget.value || null })}>{THOUGHT_LEVELS.map(([v, l]) => <option key={v} value={v}>{l.split(' ')[0]}</option>)}</Select>
        </div>
      </div>
      {promptOpen ? <label style={S.prompt}><span style={{ fontSize: 12, fontWeight: 500 }}>{t('agents.zcode.subagents.promptLabel')}</span><textarea className="codex-catalog-system-prompt" rows={8} spellCheck={false} value={sub.systemPrompt ?? ''} onChange={(e) => onPatch(sub.filePath, { systemPrompt: e.currentTarget.value })} /><small style={{ fontSize: 11, opacity: 0.7 }}>{t('agents.zcode.subagents.promptHint')}</small></label> : null}
    </div>
  );
});

export function ZCodeSubagentConfigDialog({ onClose, onSaved }: { onClose: () => void; onSaved: () => void | Promise<void> }) {
  const { t } = useI18n();
  const { loading, saving, error, setLoading, setSaving, setError } = useDialogStatus();
  const [snapshot, setSnapshot] = useState<ZCodeSubagentConfigSnapshot | null>(null);
  const [defaultModel, setDefaultModel] = useState('');
  const [defaultThoughtLevel, setDefaultThoughtLevel] = useState('');
  const [subagents, setSubagents] = useState<ZCodeSubagentItem[]>([]);
  const [models, setModels] = useState<ModelOption[]>([]);
  const [loadError, setLoadError] = useState('');
  const [search, setSearch] = useState('');
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});

  const load = useCallback(() => {
    setLoading(true); setLoadError(''); setError('');
    void getAgentModels({ client: 'zcode' }).then(setModels, () => setModels([]));
    void getZCodeSubagentConfig().then((d) => { setSnapshot(d); setDefaultModel(d.defaultSubagentModel ?? ''); setDefaultThoughtLevel(d.defaultThoughtLevel ?? ''); setSubagents(d.subagents); })
      .catch((err) => setLoadError(String(err))).finally(() => setLoading(false));
  }, [setError, setLoading]);
  useEffect(load, [load]);

  const patchSubagent = useCallback((p: string, patch: Partial<ZCodeSubagentItem>) => setSubagents((prev) => prev.map((s) => (s.filePath === p ? { ...s, ...patch } : s))), []);
  const togglePrompt = useCallback((p: string) => setExpanded((prev) => ({ ...prev, [p]: !prev[p] })), []);
  const filteredSubagents = useMemo(() => { const q = search.trim().toLowerCase(); return q ? subagents.filter((s) => s.name.toLowerCase().includes(q) || s.description.toLowerCase().includes(q)) : subagents; }, [search, subagents]);

  const save = async () => {
    if (loading || saving || !snapshot || loadError) return;
    setSaving(true); setError('');
    try { await saveZCodeSubagentConfig({ defaultSubagentModel: defaultModel || null, defaultThoughtLevel: defaultThoughtLevel || null, subagents }); await onSaved(); onClose(); }
    catch (e) { setError(String(e)); } finally { setSaving(false); }
  };

  return (
    <Dialog className="config-dialog zcode-subagent-dialog" backdropClassName="codex-catalog-backdrop" labelledBy="zcode-subagent-title" onClose={saving ? undefined : onClose} closeDisabled={saving} dismissOnBackdrop>
      <header className="config-dialog-heading" style={S.header}>
        <div style={{ flex: 1, minWidth: 0 }}>
          <h2 id="zcode-subagent-title" style={S.title}><Users size={18} style={{ flexShrink: 0 }} /><span>{t('agents.zcode.subagents.title') || 'ZCode 子智能体设置'}</span></h2>
          <p style={S.desc}>{t('agents.zcode.subagents.description') || '配置 ZCode 子智能体（Sub-agent）的全局默认模型与思考强度，以及为各子智能体分配独立的 CPA 模型。'}</p>
        </div>
        <button type="button" className="icon-button quiet" onClick={onClose} disabled={saving} aria-label={t('common.close')} style={{ flexShrink: 0, marginTop: -2 }}><X size={18} aria-hidden="true" /></button>
      </header>
      {loading ? <EmptyState variant="box" role="status" className="codex-subagent-state" icon={<LoaderCircle size={18} className="spin" />}>{t('agents.catalog.loading')}</EmptyState>
        : loadError || !snapshot ? <EmptyState variant="box" tone="error" role="alert" className="codex-subagent-state" icon={<CircleAlert size={18} />} title={t('agents.subagents.loadFailed')} action={<button type="button" className="secondary-button" onClick={load}><RotateCw size={15} />{t('common.retry')}</button>}>{loadError || null}</EmptyState>
        : <div className="zcode-subagent-body" style={S.body}>
          <section className="surface-section" style={S.defaults}>
            <label style={S.field}><strong>全局默认子智能体模型</strong><Select value={defaultModel} onChange={(e) => setDefaultModel(e.currentTarget.value)}><option value="">继承主会话默认模型</option>{models.map((m) => <option key={m.name} value={m.name}>{m.name}</option>)}</Select></label>
            <label style={S.field}><strong>全局默认思考强度 (thoughtLevel)</strong><Select value={defaultThoughtLevel} onChange={(e) => setDefaultThoughtLevel(e.currentTarget.value)}>{THOUGHT_LEVELS.map(([v, l]) => <option key={v} value={v}>{l}</option>)}</Select></label>
          </section>
          <div>
            <div style={{ ...ROW(12, 'space-between'), marginBottom: 10 }}>
              <div><strong style={{ fontSize: 14 }}>已检测到的子智能体 ({subagents.length})</strong><p style={{ margin: '2px 0 0', fontSize: 12, opacity: 0.7 }}>可为具体子智能体（如 visual-judge）指定特定的 CPA 模型或思考强度</p></div>
              <input type="text" placeholder="搜索智能体名称..." value={search} onChange={(e) => setSearch(e.currentTarget.value)} style={S.search} />
            </div>
            <div style={COL(10)}>
              {filteredSubagents.length > 0 ? filteredSubagents.map((sub) => <SubagentRow key={sub.filePath} sub={sub} models={models} saving={saving} promptOpen={Boolean(expanded[sub.filePath])} onTogglePrompt={togglePrompt} onPatch={patchSubagent} />)
                : <div style={{ textAlign: 'center', padding: 24, opacity: 0.6, fontSize: 13 }}>未发现匹配的子智能体文件</div>}
            </div>
          </div>
        </div>}
      <MessageNotice tone="error" message={error} />
      <footer className="config-dialog-actions" style={S.footer}>
        <button type="button" className="secondary-button" onClick={onClose} disabled={saving}>{t('common.cancel')}</button>
        <button type="button" className="primary-button" onClick={() => void save()} disabled={loading || saving || !snapshot || Boolean(loadError)}>{saving ? <LoaderCircle size={16} className="spin" /> : null}{t(saving ? 'common.saving' : 'common.save')}</button>
      </footer>
    </Dialog>
  );
}
