import { useCallback, useEffect, useMemo, useState } from 'react';
import { LoaderCircle, RotateCcw, SlidersHorizontal } from 'lucide-react';
import { Checkbox } from '../components/Checkbox';
import { SearchInput } from '../components/SearchInput';
import { Switch } from '../components/Switch';
import { useI18n } from '../i18n';
import { getZCodeModelCatalogEditor, saveZCodeModelCatalogEditor, type ZCodeCatalogEditorModel, type ZCodeCatalogEditorSnapshot, type ZCodeModelConfig } from '../services/zcodeModelCatalog';
import { CatalogChoiceChips, CatalogDialogShell, useCatalogDiscardGuard, useDialogStatus } from './CodexCatalogShared';

const COMMON_REASONING_LEVELS = ['disabled', 'enabled', 'low', 'medium', 'high', 'xhigh', 'max', 'ultra'];
const SCALAR_KEYS = ['contextWindow', 'maxOutputTokens', 'supportsImage', 'supportsPdf', 'supportsVideo', 'supportsJsonSchemaOutput', 'supportsNativeWebSearch', 'supportsMidConversationSystem', 'isManual', 'reasoningMap'] as const;
const NUMBER_FIELDS: ReadonlyArray<['contextWindow' | 'maxOutputTokens', string, string]> = [
  ['contextWindow', '上下文窗口 (Tokens)', '例如 1048576'],
  ['maxOutputTokens', '最大输出 Token', '留空使用默认 (例如 128000)'],
];
type BoolKey = 'supportsImage' | 'supportsPdf' | 'supportsVideo' | 'supportsJsonSchemaOutput' | 'supportsNativeWebSearch' | 'supportsMidConversationSystem';
const FEATURE_GROUPS: ReadonlyArray<{ legend: string; fixedText?: string; items: ReadonlyArray<[BoolKey, string]> }> = [
  { legend: '输入模态支持', fixedText: '文本 (必需)', items: [['supportsImage', '图像 (Vision)'], ['supportsPdf', 'PDF 文档'], ['supportsVideo', '视频']] },
  { legend: '高级特性支持', items: [['supportsJsonSchemaOutput', '结构化输出 (JSON Schema)'], ['supportsNativeWebSearch', '原生联网搜索'], ['supportsMidConversationSystem', '对话中系统消息']] },
];

const sameZCodeModelConfiguration = (a: ZCodeModelConfig, b: ZCodeModelConfig): boolean =>
  SCALAR_KEYS.every((k) => a[k] === b[k]) && a.reasoningLevels.length === b.reasoningLevels.length && b.reasoningLevels.every((l) => a.reasoningLevels.includes(l));

export function ZCodeModelCatalogDialog({ onClose, onSaved }: { onClose: () => void; onSaved: () => void | Promise<void> }) {
  const { t } = useI18n();
  const status = useDialogStatus();
  const { loading, saving, setLoading, setSaving, setError, setNotice, clear } = status;
  const [snapshot, setSnapshot] = useState<ZCodeCatalogEditorSnapshot | null>(null);
  const [models, setModels] = useState<ZCodeCatalogEditorModel[]>([]);
  const [modelOrder, setModelOrder] = useState<string[]>([]);
  const [selectedId, setSelectedId] = useState('');
  const [search, setSearch] = useState('');

  const load = useCallback(async () => {
    setLoading(true); clear();
    try {
      const next = await getZCodeModelCatalogEditor();
      setSnapshot(next); setModels(next.models); setModelOrder(next.modelOrder);
      setSelectedId((cur) => cur || next.models[0]?.id || '');
    } catch (e) { setSnapshot(null); setError(String(e)); } finally { setLoading(false); }
  }, [clear, setError, setLoading]);
  useEffect(() => { void load(); }, [load]);

  const selectedModel = useMemo(() => models.find((m) => m.id === selectedId) ?? null, [models, selectedId]);
  const filteredModels = useMemo(() => { const q = search.trim().toLowerCase(); return q ? models.filter((m) => m.id.toLowerCase().includes(q)) : models; }, [models, search]);
  const savedById = useMemo(() => new Map(snapshot?.models.map((m) => [m.id, m])), [snapshot]);
  const dirty = useMemo(() => Boolean(snapshot && (
    snapshot.models.length !== models.length || modelOrder.length !== snapshot.modelOrder.length || modelOrder.some((id, idx) => id !== snapshot.modelOrder[idx])
    || models.some((m) => { const s = savedById.get(m.id); return !s || s.enabled !== m.enabled || !sameZCodeModelConfiguration(m.configuration, s.configuration); })
  )), [modelOrder, models, savedById, snapshot]);

  const { requestClose, confirmationDialog } = useCatalogDiscardGuard(dirty, saving, onClose);
  const toggleModelEnabled = useCallback((id: string, enabled: boolean) => { setModels((prev) => prev.map((m) => (m.id === id ? { ...m, enabled } : m))); clear(); }, [clear]);

  const updateSelectedConfig = (updater: (prev: ZCodeModelConfig) => ZCodeModelConfig) => {
    if (!selectedModel) return;
    setModels((prev) => prev.map((m) => (m.id === selectedId ? { ...m, configuration: { ...updater(m.configuration), isManual: true } } : m)));
  };

  const toggleReasoningLevel = (level: string) => {
    if (!selectedModel) return;
    updateSelectedConfig((prev) => ({ ...prev, reasoningLevels: prev.reasoningLevels.includes(level) ? prev.reasoningLevels.filter((l) => l !== level) : [...prev.reasoningLevels, level] }));
  };

  const restoreSelectedDefaults = () => {
    if (!selectedModel) return;
    setModels((prev) => prev.map((m) => (m.id === selectedId ? { ...m, configuration: { ...m.defaults } } : m)));
    clear();
  };

  const editSelectedConfig = (updater: (prev: ZCodeModelConfig) => ZCodeModelConfig) => { updateSelectedConfig(updater); clear(); };
  const activeLevels = selectedModel ? selectedModel.configuration.reasoningLevels : [];
  const availableReasoningLevels = useMemo(() => [...COMMON_REASONING_LEVELS, ...(selectedModel?.configuration.reasoningLevels.filter((l) => !COMMON_REASONING_LEVELS.includes(l)) ?? [])], [selectedModel?.configuration.reasoningLevels]);

  const save = async () => {
    if (!snapshot || !dirty || loading || saving) return;
    for (const model of models) {
      for (const [field, label] of NUMBER_FIELDS) {
        const val = model.configuration[field];
        if (val != null && (!Number.isSafeInteger(val) || val < 1)) {
          setSelectedId(model.id);
          setError(`${model.id}: ${label} >= 1`);
          return;
        }
      }
    }
    setSaving(true); clear();
    try {
      const next = await saveZCodeModelCatalogEditor({ models, modelOrder });
      setSnapshot(next); setModels(next.models); setModelOrder(next.modelOrder);
      setNotice(t('agents.zcode.catalog.saved') || 'ZCode 模型列表与规则已保存并同步至 provider_config.json');
      await onSaved();
    } catch (e) { setError(String(e)); } finally { setSaving(false); }
  };

  return (
    <CatalogDialogShell
      titleId="zcode-catalog-title" status={status}
      title={<><SlidersHorizontal size={18} style={{ display: 'inline', verticalAlign: 'middle', marginRight: 8 }} />{t('agents.zcode.catalog.title') || 'ZCode 模型列表与规则设置'}</>}
      subtitle={t('agents.zcode.catalog.subtitle') || '管理注入到 ZCode 的可用模型、显示与隐藏、上下文窗口及参数规则。'} extraSubtitle={t('agents.systemPrompt.zcodeCatalogHint')}
      onRequestClose={() => void requestClose()} hint={t(dirty ? 'agents.catalog.unsaved' : 'agents.catalog.saveHint')}
      footerClassName="dialog-footer codex-catalog-footer" footerHintClassName="codex-catalog-footer-hint" footerActionsClassName="dialog-footer-actions codex-catalog-footer-actions"
      saveDisabled={!snapshot || !dirty || loading || saving} onSave={() => void save()} confirmationDialog={confirmationDialog}
      footerLeft={<div><button type="button" className="secondary-button" onClick={restoreSelectedDefaults} disabled={saving || !selectedModel}><RotateCcw size={15} />恢复推荐配置</button></div>}
      sidebar={
        <>
          <SearchInput containerClassName="codex-catalog-search" size="default" value={search} onChange={setSearch} placeholder={t('agents.catalog.search') || '搜索模型 ID'} />
          <div className="codex-catalog-models" role="listbox">
            {loading ? <div className="codex-catalog-state"><LoaderCircle size={18} className="spin" />{t('agents.catalog.loading')}</div>
              : filteredModels.length ? filteredModels.map((model) => (
                <button type="button" key={model.id} className={model.id === selectedId ? 'active' : ''} onClick={() => setSelectedId(model.id)}>
                  <strong style={{ display: 'block', textAlign: 'left' }}>{model.id}</strong>
                  <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', width: '100%', gap: 8, marginTop: 2 }}>
                    <div style={{ display: 'flex', gap: 6, fontSize: 11, opacity: 0.8, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                      {model.configuration.contextWindow ? <span>{Math.round(model.configuration.contextWindow / 1024)}K</span> : null}
                      {model.configuration.supportsImage ? <span>· 视觉</span> : null}
                    </div>
                    <div style={{ flexShrink: 0 }} onClick={(e) => e.stopPropagation()}><Switch size="sm" checked={model.enabled} title={model.enabled ? '在 ZCode 中启用' : '在 ZCode 中隐藏'} onChange={(e) => toggleModelEnabled(model.id, e?.target?.checked ?? !model.enabled)} /></div>
                  </div>
                </button>
              )) : <div className="codex-catalog-state">{t('agents.catalog.empty')}</div>}
          </div>
        </>
      }
      editor={selectedModel ? (
        <div className="codex-catalog-form">
          <div className="codex-catalog-model-heading" style={{ gridColumn: '1 / -1' }}><div><h3>{selectedModel.id}</h3><span className="customized">已由 CPA 代管下发规格（ZCode 软件端显示为手动自定义配置，关闭其内部默认配置）</span></div></div>
          {NUMBER_FIELDS.map(([key, label, placeholder]) => (
            <label key={key}><span>{label}</span><input type="number" min={1} step={1024} value={selectedModel.configuration[key] ?? ''} placeholder={placeholder} onChange={(e) => { const raw = e.currentTarget.value; editSelectedConfig((p) => ({ ...p, [key]: raw ? Number(raw) : undefined })); }} /></label>
          ))}
          <CatalogChoiceChips legend="思考等级 (reasoningLevel)" options={availableReasoningLevels} selected={activeLevels} onToggle={(level) => { toggleReasoningLevel(level); clear(); }} />
          {FEATURE_GROUPS.map(({ legend, fixedText, items }) => (
            <fieldset key={legend} className="wide codex-catalog-choice-group surface-frame">
              <legend>{legend}</legend>
              <div className="codex-catalog-checkboxes">
                {fixedText ? <label><Checkbox checked disabled onChange={() => undefined} /><span>{fixedText}</span></label> : null}
                {items.map(([key, label]) => <label key={key}><Checkbox checked={selectedModel.configuration[key]} onChange={(e) => { const checked = e.currentTarget.checked; editSelectedConfig((p) => ({ ...p, [key]: checked })); }} /><span>{label}</span></label>)}
              </div>
            </fieldset>
          ))}
        </div>
      ) : <div className="codex-catalog-state">{t('agents.catalog.empty')}</div>}
    />
  );
}
