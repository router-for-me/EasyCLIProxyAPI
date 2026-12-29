import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { AlertTriangle, Eye, EyeOff, KeyRound, RefreshCw } from 'lucide-react';
import { isMap, parseDocument } from 'yaml';
import { IconButton } from '../../components/Button';
import { useConfirmation } from '../../components/ConfirmationDialog';
import { Dialog } from '../../components/Dialog';
import { PageHeader } from '../../components/PageHeader';
import { Switch } from '../../components/Switch';
import { Tabs } from '../../components/Tabs';
import { useI18n } from '../../i18n';
import { APP_NAVIGATION_REQUEST_EVENT, requestAppNavigation, type AppNavigationRequest } from '../../navigation';
import { useCoreRuntime } from '../../coreRuntime';
import { readConfigDocument, saveConfigDocument, type ConfigDocument } from '../../services/configDocument';
import { restartCoreProcess, startCoreProcess } from '../../services/coreLifecycle';
import { selectedTargetRevision } from '../../services/remoteCpa';
import { takeConfigManagementField } from '../../services/configManagementNavigation';
import { addCloudRules, fetchLatestSensitiveWordRules, type WordEntry } from '../../services/sensitiveWords';
import { invalidSensitiveRule } from '../../services/sensitivePatterns';
import { sensitiveWordsMessages } from '../../i18n/sensitiveWords';
import { templateText } from '../../i18n/templateConfig';
import { ConfigSearch } from './components/ConfigSearch';
import { ConfigSection } from './components/sections/ConfigSections';
import {
  COMMON_FIELD_IDS,
  CONFIG_TAB_IDS,
  FIELD_VALUE_KEYS,
  SECTION_VALIDATION_FIELDS,
  type ConfigEditorMode,
  type ConfigTabId,
} from './constants';
import { configDocumentMessages } from './configDocumentMessages';
import { KeyRemarksContext } from './keyRemarks';
import { CONFIG_FIELD_SEARCH_INDEX, configFieldDomId, type ConfigFieldSearchEntry } from './searchIndex';
import { preloadConfigTranslations, useTranslation } from './translation';
import { useVisualConfig } from './useVisualConfig';
import { prefersReducedMotion } from './utilities';
import {
  generateManagementSecretKey,
  isHashedManagementSecretKey,
  patchYamlManagementFallback,
  readManagementFallbackState,
} from './yamlManagementFallback';
import './configManagement.css';

// Lazy-load CodeMirror (~350 KiB) only when entering Source mode.
const ConfigSourceEditor = lazy(() =>
  import('./components/ConfigSourceEditor').then((m) => ({ default: m.ConfigSourceEditor })),
);

const previewCopy = {
  en: { hint: 'Browser preview only. Changes do not affect a CPA instance and reset when you refresh.', validation: 'Fix the highlighted settings before continuing.', applyError: 'Could not apply the form changes to this YAML document.' },
  'zh-CN': { hint: '仅浏览器预览。修改不会应用到 CPA 实例，刷新页面后恢复示例配置。', validation: '请先修正标记的配置项。', applyError: '无法将表单更改写入当前 YAML 文档。' },
  'zh-TW': { hint: '僅供瀏覽器預覽。修改不會套用至 CPA 執行個體，重新整理後恢復範例設定。', validation: '請先修正標記的設定項目。', applyError: '無法將表單變更寫入目前的 YAML 文件。' },
  ja: { hint: 'ブラウザーでのプレビュー専用です。変更は CPA に反映されず、再読み込みでリセットされます。', validation: 'マークされた設定を修正してください。', applyError: 'フォームの変更を YAML に適用できませんでした。' },
  tr: { hint: 'Bu bir tarayıcı önizlemesidir. Değişiklikler hiçbir CPA örneğini etkilemez ve sayfa yenilendiğinde sıfırlanır.', validation: 'Devam etmeden önce işaretlenen ayarları düzeltin.', applyError: 'Formdaki değişiklikler bu YAML belgesine uygulanamadı.' },
  'pt-BR': { hint: 'Somente pré-visualização no navegador. As alterações não afetam nenhuma instância CPA e voltam ao original quando você recarrega a página.', validation: 'Corrija as configurações destacadas antes de continuar.', applyError: 'Não foi possível aplicar as alterações do formulário a este documento YAML.' },
  ru: { hint: 'Только предпросмотр. Изменения не влияют на CPA и сбрасываются при обновлении страницы.', validation: 'Исправьте отмеченные параметры.', applyError: 'Не удалось применить изменения формы к документу YAML.' },
};

const panelId = 'mock-config-section-panel';
const tabId = (id: ConfigTabId) => `mock-config-tab-${id}`;
const commonFields = new Set<string>(COMMON_FIELD_IDS);
const SEARCH_INDEX_BY_FIELD = new Map(CONFIG_FIELD_SEARCH_INDEX.map((e) => [e.fieldId, e]));

const connectionFields = [
  ['server.host', 'host'], ['server.port', 'port'], ['server.tls.enable', 'tls.enable'],
  ['server.tls.cert', 'tls.cert'], ['server.tls.key', 'tls.key'],
  ['management.secret-key', 'remote-management.secret-key'], ['management.allow-remote', 'remote-management.allow-remote'],
] as const;

function reviewConfigChanges(baseline: string, draft: string) {
  const before = parseDocument(baseline, { merge: true });
  const after = parseDocument(draft, { merge: true });
  if (after.errors.length || !isMap(after.contents)) throw new Error('Invalid YAML');
  const beforeValues: unknown = before.errors.length ? undefined : before.toJS({ mapAsMap: true });
  const afterValues: unknown = after.toJS({ mapAsMap: true });
  const readPath = (values: unknown, path: string) =>
    path.split('.').reduce<unknown>((parent, part) => (parent instanceof Map ? parent.get(part) : undefined), values);
  const readField = (values: unknown, path: string, legacy: string) => {
    const value = readPath(values, path);
    return value === undefined ? readPath(values, legacy) : value;
  };
  for (const provider of ['antigravity', 'devin']) {
    const key = provider + '.sensitive-patterns-replace';
    const row = invalidSensitiveRule(readField(afterValues, 'oauth.providers.' + key, key));
    if (row !== null) return { invalidPattern: { provider, row } };
  }
  const fields = connectionFields
    .filter(([path, legacy]) => !Object.is(readField(beforeValues, path, legacy), readField(afterValues, path, legacy)))
    .map(([path]) => path);
  const hasKeys = (values: unknown) => {
    const keys = readField(values, 'access.api-keys', 'api-keys');
    return Array.isArray(keys) && keys.some((key) => typeof key === 'string' && key.trim());
  };
  return { fields, removesAllKeys: hasKeys(beforeValues) && !hasKeys(afterValues) };
}

type DiffPart = { value: string; added?: boolean; removed?: boolean };

function YamlDiffView({ before, after }: { before: string; after: string }) {
  const { t } = useI18n();
  const [parts, setParts] = useState<DiffPart[] | null>(null);
  useEffect(() => {
    let active = true;
    void import('diff').then(({ diffLines }) => {
      if (active) setParts(diffLines(before, after));
    });
    return () => { active = false; };
  }, [before, after]);

  if (!parts) return null;
  return (
    <pre className="mock-config-diff" aria-label={t('config.yamlDiff')}>
      {parts.flatMap((part, partIndex) =>
        part.value.replace(/\n$/, '').split('\n').map((line, lineIndex) => (
          <span key={`${partIndex}-${lineIndex}`} data-change={part.added ? 'added' : part.removed ? 'removed' : 'unchanged'}>
            {part.added ? '+ ' : part.removed ? '− ' : '  '}
            {line}
          </span>
        )),
      )}
    </pre>
  );
}

export default function ConfigManagementPage({ revision, remote, preview, reconnect }: {
  revision: number; remote: boolean; preview: boolean; reconnect: () => void;
}) {
  const { locale, t: appText } = useI18n();
  const { t } = useTranslation();
  const copy = previewCopy[locale];
  const messages = configDocumentMessages(locale);
  const title = appText('app.nav.configManagement');
  const [document, setDocument] = useState<ConfigDocument | null>(null);
  const saved = document?.yaml ?? '';
  const requireRetention = useMemo(() => !remote && !preview && Boolean(saved) &&
    parseDocument(saved).hasIn(['observability', 'usage', 'redis-usage-queue-retention-seconds']), [remote, preview, saved]);
  const [source, setSource] = useState('');
  const [mode, setMode] = useState<ConfigEditorMode>('visual');
  const [section, setSection] = useState<ConfigTabId>('common');
  const [jump, setJump] = useState<{ fieldId: string } | null>(null);
  const [requestedField, setRequestedField] = useState<string>();
  const [pending, setPending] = useState<{ yaml: string; fields: string[]; removesAllKeys: boolean } | null>(null);
  const [notice, setNotice] = useState('');
  const [error, setError] = useState('');
  const [requestError, setRequestError] = useState<keyof typeof messages | null>(null);
  const [busy, setBusy] = useState(true);
  const [verify, setVerify] = useState(false);
  const [offline, setOffline] = useState(false);
  const [restartRequired, setRestartRequired] = useState(false);
  const [remarkDraft, setRemarkDraft] = useState(() => new Map<string, string>());
  const [showFallbackSecret, setShowFallbackSecret] = useState(false);
  const alive = useRef(false);
  const { publishStatus } = useCoreRuntime();
  const { askConfirmation, confirmationDialog } = useConfirmation();
  const {
    visualValues, visualDirty, visualDirtyFields, visualParseError, visualValidationErrors,
    visualHasPayloadValidationErrors, loadVisualValuesFromYaml, applyVisualChangesToYaml, setVisualValues,
  } = useVisualConfig('', requireRetention);

  const dirty = (!offline && (source !== saved || visualDirty)) || remarkDraft.size > 0;
  const readOnly = !document?.etag || busy || offline || restartRequired || requestError === 'restartRequired';
  const isLocalYamlFallback = document?.source === 'localYamlFallback';
  const fallbackManagement = useMemo(() => readManagementFallbackState(source), [source]);
  const fallbackAllowRemote = mode === 'visual' && visualDirty ? visualValues.rmAllowRemote : fallbackManagement.allowRemote;
  const fallbackSecretKey = mode === 'visual' && visualDirty ? visualValues.rmSecretKey : fallbackManagement.secretKey;
  const fallbackIsHashedKey = isHashedManagementSecretKey(fallbackSecretKey);

  const invalidSections = useMemo(
    () =>
      CONFIG_TAB_IDS.filter((id) =>
        id === 'payload'
          ? visualHasPayloadValidationErrors
          : id === 'common'
            ? Boolean(visualValidationErrors.port)
            : SECTION_VALIDATION_FIELDS[id].some((field) => Boolean(visualValidationErrors[field])),
      ),
    [visualHasPayloadValidationErrors, visualValidationErrors],
  );

  const dirtyTabs = useMemo(() => {
    const tabs = new Set<ConfigTabId>();
    if (!visualDirtyFields.size) return tabs;
    for (const entry of CONFIG_FIELD_SEARCH_INDEX) {
      if (FIELD_VALUE_KEYS[entry.fieldId]?.some((f) => visualDirtyFields.has(f))) {
        tabs.add(entry.sectionId);
        if (commonFields.has(entry.fieldId)) tabs.add('common');
      }
    }
    return tabs;
  }, [visualDirtyFields]);

  const notes = useMemo(() => new Map(document?.remarks.map(({ key, remark }) => [key, remark])), [document?.remarks]);
  const keyRemarksValue = useMemo(
    () => ({
      get: (key: string) => remarkDraft.get(key) ?? notes.get(key),
      set: (key: string, remark: string) =>
        setRemarkDraft((prev) => {
          const next = new Map(prev);
          if (remark === (notes.get(key) ?? '')) next.delete(key);
          else next.set(key, remark);
          return next;
        }),
    }),
    [notes, remarkDraft],
  );

  useEffect(() => {
    void preloadConfigTranslations(locale);
  }, [locale]);

  useEffect(() => {
    const field = takeConfigManagementField(revision);
    if (field) setRequestedField(field);
  }, [revision]);

  useEffect(() => {
    if (!requestedField || !document || visualParseError || busy) return;
    const entry = SEARCH_INDEX_BY_FIELD.get(requestedField);
    setRequestedField(undefined);
    if (!entry) return;
    setMode('visual');
    setSection(entry.sectionId);
    setJump({ fieldId: entry.fieldId });
  }, [busy, document, requestedField, visualParseError]);

  useEffect(() => {
    alive.current = true;
    let cancelled = false;
    void readConfigDocument(revision)
      .then((value) => {
        if (cancelled || selectedTargetRevision() !== revision) return;
        setDocument(value);
        setSource(value.yaml);
        if (!loadVisualValuesFromYaml(value.yaml).ok) setMode('source');
      })
      .catch((reason: unknown) => {
        if (!cancelled && selectedTargetRevision() === revision) setRequestError(documentError(reason));
      })
      .finally(() => { if (!cancelled) setBusy(false); });
    return () => { alive.current = false; cancelled = true; };
  }, [loadVisualValuesFromYaml, revision]);

  useEffect(() => {
    if (!dirty && !busy) return;
    const guard = (event: Event) => {
      const navigation = event as AppNavigationRequest;
      navigation.preventDefault();
      if (busy) return;
      setPending(null);
      void askConfirmation({ title, message: t('config_management.reload_confirm_message') }).then((confirmed) => {
        if (confirmed) navigation.detail();
      });
    };
    const unload = (event: BeforeUnloadEvent) => { event.preventDefault(); event.returnValue = true; };
    window.addEventListener(APP_NAVIGATION_REQUEST_EVENT, guard);
    window.addEventListener('beforeunload', unload);
    return () => {
      window.removeEventListener(APP_NAVIGATION_REQUEST_EVENT, guard);
      window.removeEventListener('beforeunload', unload);
    };
  }, [askConfirmation, busy, dirty, t, title]);

  useEffect(() => {
    if (!jump) return;
    const fieldId = (jump.fieldId === 'tlsCert' || jump.fieldId === 'tlsKey') && !visualValues.tlsEnable ? 'tlsEnable' : jump.fieldId;
    const target = window.document.getElementById(configFieldDomId(fieldId));
    if (!target) return;
    for (let group = target.closest('details'); group; group = group.parentElement?.closest('details') ?? null) group.open = true;
    const wrappedGroup = target.querySelector('details');
    if (wrappedGroup) wrappedGroup.open = true;
    const frame = requestAnimationFrame(() => {
      target.classList.add('mock-config-field-highlight');
      target.scrollIntoView({ behavior: prefersReducedMotion() ? 'instant' : 'smooth', block: 'center', inline: 'nearest' });
      const control =
        target.querySelector<HTMLElement>('input:not(:disabled), [role="combobox"]:not(:disabled)') ??
        target.querySelector<HTMLElement>('summary, button:not(:disabled)');
      control?.focus({ preventScroll: true });
    });
    const timer = window.setTimeout(() => target.classList.remove('mock-config-field-highlight'), 1800);
    return () => { cancelAnimationFrame(frame); window.clearTimeout(timer); target.classList.remove('mock-config-field-highlight'); };
  }, [jump, section, visualValues.tlsEnable]);

  const jumpToField = useCallback((entry: ConfigFieldSearchEntry) => {
    setSection(entry.sectionId);
    setJump({ fieldId: entry.fieldId });
  }, []);

  const setSourceDraft = useCallback((yaml: string) => {
    setSource(yaml);
    setNotice('');
    setError('');
    return loadVisualValuesFromYaml(yaml);
  }, [loadVisualValuesFromYaml]);

  function documentError(reason: unknown, fallback: 'unavailable' | 'verifyRequired' = 'unavailable') {
    switch (reason) {
      case 'startCore': case 'restartRequired': case 'targetChanged': case 'unsupported': case 'readOnly':
      case 'rejected': case 'conflict': case 'verifyRequired': case 'unavailable': return reason;
      default: return fallback;
    }
  }

  const isCurrent = () => alive.current && selectedTargetRevision() === revision;

  const importCloudRules = async () => {
    if (readOnly || verify) return;
    setBusy(true);
    setNotice('');
    setError('');
    try {
      const catalog = await fetchLatestSensitiveWordRules();
      if (!isCurrent()) return;
      const providers = ['antigravity', 'devin'] as const;
      const entries = providers.flatMap((provider) => [
        ...visualValues[`${provider}SensitiveWords`].map((target, index): WordEntry => ({ id: `${provider}-word-${index}`, provider, kind: 'obfuscate', target, replacement: '' })),
        ...Object.entries(visualValues[`${provider}SensitiveWordsReplace`]).map(([target, replacement], index): WordEntry => ({ id: `${provider}-replace-${index}`, provider, kind: 'replace', target, replacement })),
      ]);
      const added = addCloudRules(entries, catalog.rules).slice(entries.length);
      if (added.length) {
        const wordsFor = (p: (typeof providers)[number]) => added.filter((r) => r.provider === p && r.kind === 'obfuscate').map((r) => r.target);
        const replaceFor = (p: (typeof providers)[number]) => Object.fromEntries(added.filter((r) => r.provider === p && r.kind === 'replace').map((r) => [r.target, r.replacement]));
        setVisualValues({
          antigravitySensitiveWords: [...visualValues.antigravitySensitiveWords, ...wordsFor('antigravity')],
          devinSensitiveWords: [...visualValues.devinSensitiveWords, ...wordsFor('devin')],
          antigravitySensitiveWordsReplace: { ...visualValues.antigravitySensitiveWordsReplace, ...replaceFor('antigravity') },
          devinSensitiveWordsReplace: { ...visualValues.devinSensitiveWordsReplace, ...replaceFor('devin') },
        });
      }
      setNotice(added.length ? messages.cloudRulesAdded : messages.noNewCloudRules);
    } catch {
      if (isCurrent()) setError(messages.cloudRulesFailed);
    } finally {
      if (isCurrent()) setBusy(false);
    }
  };

  const acceptDocument = (next: ConfigDocument, draft = next.yaml) => {
    setDocument(next);
    setOffline(false);
    if (!setSourceDraft(draft).ok || draft !== next.yaml) setMode('source');
  };

  const applyFallbackPatch = (patch: { allowRemote?: boolean; secretKey?: string }) => {
    if (readOnly) return;
    const baseYaml = mode === 'visual' && visualDirty ? materialize() : source;
    if (baseYaml === null) return;
    try { setSourceDraft(patchYamlManagementFallback(baseYaml, patch)); }
    catch { setError(copy.applyError); }
  };

  const validate = () => {
    if (!invalidSections.length) return true;
    setError(copy.validation);
    const invalidSection = invalidSections.includes(section) ? section : invalidSections[0];
    setMode('visual');
    setSection(invalidSection);
    if (invalidSection === 'common') setJump({ fieldId: 'port' });
    else if (invalidSection !== 'payload') {
      const field = SECTION_VALIDATION_FIELDS[invalidSection].find((key) => visualValidationErrors[key]);
      const entry = CONFIG_FIELD_SEARCH_INDEX.find(
        (item) => item.sectionId === invalidSection && (item.fieldId === field || FIELD_VALUE_KEYS[item.fieldId]?.includes(field ?? '')),
      );
      if (entry) setJump({ fieldId: entry.fieldId });
    }
    return false;
  };

  const materialize = () => {
    if (!visualDirty) return source;
    try {
      const yaml = applyVisualChangesToYaml(source, 'draft');
      if (yaml !== source) return yaml;
    } catch { /* fall through */ }
    setError(copy.applyError);
    return null;
  };

  const changeMode = (next: ConfigEditorMode) => {
    if (next === mode || visualParseError) return;
    if (next === 'source') {
      if (!validate()) return;
      const yaml = materialize();
      if (yaml === null) return;
      setSourceDraft(yaml);
    }
    setMode(next);
  };

  const reset = async (reload: boolean) => {
    if (busy) return;
    if (dirty && !(await askConfirmation({ title, message: t(reload ? 'config_management.reload_confirm_message' : 'config_management.discard_confirm_message') }))) return;
    if (!isCurrent()) return;
    if (reload) await refresh(false);
    else { setSourceDraft(saved); setRemarkDraft(new Map()); }
  };

  const refresh = async (keepDraft: boolean) => {
    const draft = keepDraft && !offline ? materialize() : undefined;
    if (draft === null) return;
    setBusy(true);
    setRequestError(null);
    try {
      const next = await readConfigDocument(revision);
      if (!isCurrent()) return;
      acceptDocument(next, draft);
      if (!keepDraft) setRemarkDraft(new Map());
      setVerify(false);
      setRestartRequired(false);
      setNotice(keepDraft && !offline ? messages.reviewedAgain : t('config_management.status_loaded'));
    } catch (reason) {
      if (isCurrent()) setRequestError(documentError(reason));
    } finally {
      if (isCurrent()) setBusy(false);
    }
  };

  const changeCore = async (restart: boolean) => {
    setBusy(true);
    try {
      const status = await (restart ? restartCoreProcess() : startCoreProcess());
      if (!isCurrent()) return;
      publishStatus(status);
      if (!status.ready) throw new Error();
      setRestartRequired(false);
      await refresh(dirty || offline);
    } catch {
      if (isCurrent()) setError(messages.lifecycleFailed);
    } finally {
      if (isCurrent()) setBusy(false);
    }
  };

  const reviewSave = () => {
    if (readOnly || verify || visualParseError || !validate()) return;
    const yaml = materialize();
    if (yaml === null || (yaml === saved && !remarkDraft.size)) return;
    try {
      const review = reviewConfigChanges(saved, yaml);
      if (review.invalidPattern) {
        const { provider, row } = review.invalidPattern;
        setError(`${provider} · ${appText('config.sensitiveWords.invalidPattern', { row })}`);
        if (mode === 'visual') {
          setSection('advanced');
          setJump({ fieldId: provider + 'SensitivePatternsReplace' });
        }
        return;
      }
      setPending({ yaml, ...review });
    } catch { setError(messages.rejected); }
  };

  const confirmSave = async () => {
    if (!pending || !document?.etag || busy || verify || !isCurrent()) return;
    const wasLocalFallback = document.source === 'localYamlFallback';
    setBusy(true);
    setRequestError(null);
    setPending(null);
    try {
      const result = await saveConfigDocument(revision, document.etag, pending.yaml, [...remarkDraft].map(([key, remark]) => ({ key, remark })));
      if (!isCurrent()) return;
      if (result.document) acceptDocument(result.document);
      else { setSourceDraft(pending.yaml); setOffline(true); setVerify(true); }
      if (result.restartRequired) setRestartRequired(true);
      if (!result.remarksFailed) setRemarkDraft(new Map());
      const primaryNotice = !result.document
        ? messages.savedOffline
        : wasLocalFallback && result.document.source === 'managementApi'
          ? messages.localFallbackRecovered
          : result.document.source === 'localYamlFallback'
            ? messages.localFallbackSavedStillUnavailable
            : result.readbackChanged
              ? messages.readbackChanged
              : t('config_management.save_success');
      setNotice([primaryNotice, result.syncFailed && messages.syncFailed, result.remarksFailed && messages.remarksFailed].filter(Boolean).join(' '));
    } catch (reason) {
      if (!isCurrent()) return;
      const failure = documentError(reason, 'verifyRequired');
      setRequestError(failure);
      if (failure === 'conflict' || failure === 'verifyRequired' || failure === 'readOnly') setVerify(true);
    } finally {
      if (isCurrent()) setBusy(false);
    }
  };

  const modeSwitch = (
    <div className="mock-config-modes" role="group" aria-label={t('config_management.mode.label')}>
      <button type="button" aria-pressed={mode === 'visual'} disabled={busy || Boolean(visualParseError)} onClick={() => changeMode('visual')}>{t('config_management.mode.visual')}</button>
      <button type="button" aria-pressed={mode === 'source'} disabled={busy} onClick={() => changeMode('source')}>{t('config_management.mode.source')}</button>
    </div>
  );
  const reloadButton = (
    <IconButton size="compact" quiet={false} className="mock-config-reload" disabled={busy} onClick={() => void reset(true)} title={t('config_management.reload')} aria-label={t('config_management.reload')}>
      <RefreshCw size={15} aria-hidden="true" />
    </IconButton>
  );
  const validationNotice = visualParseError || error
    ? <p className="mock-config-error" role="alert">{visualParseError ? t('config_management.visual_mode_unavailable_detail', { message: visualParseError }) : error}</p>
    : null;

  const handleVisualChange = useCallback(
    (changes: Parameters<typeof setVisualValues>[0]) => { setVisualValues(changes); setNotice(''); setError(''); },
    [setVisualValues],
  );

  return (
    <section className="mock-config-page" data-config-management data-mock-config-management={preview ? '' : undefined} aria-label={title} aria-busy={busy}>
      {!document && <PageHeader className="mock-config-navrow mock-config-source-bar" title={title} hideTitleVisually actions={reloadButton} />}
      {document && mode === 'visual' && isLocalYamlFallback && (
        <PageHeader className="mock-config-navrow mock-config-source-bar" title={title} actionsClassName="mock-config-toolbar" actions={<>{modeSwitch}{reloadButton}</>} />
      )}
      {document && mode === 'visual' && !isLocalYamlFallback && (
        <PageHeader
          className="mock-config-navrow"
          title={title}
          actionsClassName="mock-config-toolbar"
          tabs={
            <Tabs
              className="mock-config-tabs secondary-page-tabs"
              aria-label={title}
              value={section}
              onChange={(next) => { setSection(next); setJump(null); }}
              items={CONFIG_TAB_IDS.map((id) => ({
                value: id,
                id: tabId(id),
                panelId,
                label: (
                  <>
                    {t(`config_management.visual.sections.${id}.title`)}
                    {invalidSections.includes(id)
                      ? <span className="mock-config-tab-error" aria-label={copy.validation}>!</span>
                      : dirtyTabs.has(id) && <span className="mock-config-tab-dirty" aria-label={t('config_management.status_dirty_short')}>•</span>}
                  </>
                ),
              }))}
            />
          }
          actions={<><ConfigSearch onJump={jumpToField} />{modeSwitch}{reloadButton}</>}
        />
      )}
      {preview && <p className="mock-config-preview-hint">{copy.hint}</p>}
      {busy && !document && <p role="status">{appText('common.loading')}</p>}
      {requestError && <p role="alert" className="mock-config-error">{messages[requestError]}</p>}
      {requestError === 'startCore' && !remote && <div><button type="button" className="secondary-button" disabled={busy} onClick={() => void changeCore(false)}>{messages.start}</button></div>}
      {remote && (offline || requestError === 'unavailable' || requestError === 'unsupported') && <div><button type="button" className="secondary-button" disabled={busy} onClick={() => requestAppNavigation(reconnect)}>{messages.reconnect}</button></div>}
      {(restartRequired || requestError === 'restartRequired') && <div>{requestError !== 'restartRequired' && <p>{messages.restartRequired}</p>}<button type="button" className="secondary-button" disabled={busy} onClick={() => void changeCore(true)}>{messages.restart}</button></div>}
      {verify && !offline && <div><button type="button" className="secondary-button" disabled={busy} onClick={() => void refresh(true)}>{messages.verify}</button></div>}
      {document && !document.etag && <p role="status">{messages.readOnly}</p>}
      {document?.remarksUnavailable && <p role="status">{messages.remarksUnavailable}</p>}
      {!document && validationNotice}
      {document && (mode === 'source' ? (
        <Suspense fallback={<p>{appText('common.loading')}</p>}>
          <ConfigSourceEditor value={source} onChange={setSourceDraft} title={title} modeSwitch={modeSwitch} reloadAction={reloadButton} validationNotice={validationNotice} readOnly={readOnly} />
        </Suspense>
      ) : isLocalYamlFallback ? (
        <>
          {validationNotice}
          <section className="mock-config-fallback-card" aria-label={messages.localFallbackTitle} data-local-yaml-fallback>
            <header className="mock-config-fallback-head">
              <span className="mock-config-fallback-badge" aria-hidden="true"><AlertTriangle size={18} /></span>
              <div className="mock-config-fallback-heading"><h2>{messages.localFallbackTitle}</h2><p>{messages.localFallbackHint}</p></div>
            </header>
            {fallbackManagement.valid && (
              <div className="mock-config-fallback-body">
                <div className="mock-config-fallback-item mock-config-fallback-item-inline">
                  <div className="mock-config-fallback-item-copy">
                    <div className="mock-config-fallback-label-row">
                      <label className="mock-config-fallback-label" htmlFor="cfg-fallback-allow-remote">{messages.localFallbackAllowRemote}</label>
                      <code className="mock-config-fallback-key-pill">allow-remote</code>
                    </div>
                    <p className="mock-config-fallback-desc">{messages.localFallbackAllowRemoteDesc}</p>
                  </div>
                  <Switch id="cfg-fallback-allow-remote" checked={fallbackAllowRemote} disabled={readOnly} aria-label={messages.localFallbackAllowRemote} onChange={(e) => applyFallbackPatch({ allowRemote: e.target.checked })} />
                </div>
                <div className="mock-config-fallback-item">
                  <div className="mock-config-fallback-item-copy">
                    <div className="mock-config-fallback-label-row">
                      <label className="mock-config-fallback-label" htmlFor="cfg-fallback-secret-key">{messages.localFallbackSecretKey}</label>
                      <code className="mock-config-fallback-key-pill">secret-key</code>
                    </div>
                    <p className="mock-config-fallback-desc">{messages.localFallbackSecretKeyDesc}</p>
                  </div>
                  <div className="mock-config-fallback-secret-row">
                    <input id="cfg-fallback-secret-key" className="input mock-config-fallback-secret-input" type={showFallbackSecret ? 'text' : 'password'} autoComplete="new-password" value={fallbackIsHashedKey ? '' : fallbackSecretKey} placeholder={fallbackIsHashedKey ? messages.localFallbackHashedKeyHint : messages.localFallbackSecretKeyPlaceholder} disabled={readOnly} onChange={(e) => applyFallbackPatch({ secretKey: e.target.value })} />
                    <IconButton size="md" quiet={false} className="mock-config-fallback-eye-btn" disabled={readOnly} aria-label={showFallbackSecret ? messages.localFallbackHideKey : messages.localFallbackShowKey} title={showFallbackSecret ? messages.localFallbackHideKey : messages.localFallbackShowKey} onClick={() => setShowFallbackSecret((prev) => !prev)}>
                      {showFallbackSecret ? <EyeOff size={15} aria-hidden="true" /> : <Eye size={15} aria-hidden="true" />}
                    </IconButton>
                    <button type="button" className="secondary-button mock-config-fallback-gen-btn" disabled={readOnly} onClick={() => { setShowFallbackSecret(true); applyFallbackPatch({ secretKey: generateManagementSecretKey() }); }}>
                      <KeyRound size={14} aria-hidden="true" /><span>{messages.localFallbackGenerateKey}</span>
                    </button>
                  </div>
                  {fallbackIsHashedKey && <p className="mock-config-fallback-warn-note">{messages.localFallbackHashedKeyHint}</p>}
                </div>
              </div>
            )}
            {document.localFilePath && <div className="mock-config-fallback-file" title={document.localFilePath}><span>{messages.localFallbackFilePath}</span><code>{document.localFilePath}</code></div>}
            <footer className="mock-config-fallback-foot">
              <div className="mock-config-fallback-foot-left">
                <button type="button" className="secondary-button" disabled={busy} onClick={() => void reset(true)}>{messages.localFallbackRetryApi}</button>
                {!remote && <button type="button" className="secondary-button" disabled={busy} onClick={() => void changeCore(true)}>{messages.restart}</button>}
              </div>
              <div className="mock-config-fallback-foot-right">
                {dirty && <button type="button" className="secondary-button" disabled={busy || offline} onClick={() => void reset(false)}>{t('config_management.actions.discard')}</button>}
                <button type="button" className="primary-button" disabled={!dirty || readOnly || verify || Boolean(visualParseError)} onClick={reviewSave}>{t('config_management.actions.save')}</button>
              </div>
            </footer>
            {notice && <p className="mock-config-fallback-status" role="status">{notice}</p>}
          </section>
        </>
      ) : (
        <>
          {validationNotice}
          <div id={panelId} role="tabpanel" aria-labelledby={tabId(section)}>
            <KeyRemarksContext.Provider value={keyRemarksValue}>
              <ConfigSection
                section={section}
                values={visualValues}
                validationErrors={visualValidationErrors}
                disabled={readOnly}
                headerAction={section === 'advanced' ? (
                  <button type="button" className="secondary-button compact-button" disabled={readOnly || verify} onClick={() => void importCloudRules()}>
                    {templateText(sensitiveWordsMessages.addLatest, locale)}
                  </button>
                ) : undefined}
                onChange={handleVisualChange}
              />
            </KeyRemarksContext.Provider>
          </div>
        </>
      ))}
      {!(isLocalYamlFallback && mode === 'visual') && (
        <footer className="mock-config-footer">
          <span role="status">{[notice, dirty && t('config_management.status_dirty')].filter(Boolean).join(' ')}</span>
          {dirty && (
            <div className="mock-config-actions">
              <button type="button" className="secondary-button" disabled={busy || offline} onClick={() => void reset(false)}>{t('config_management.actions.discard')}</button>
              <button type="button" className="primary-button" disabled={readOnly || verify || Boolean(visualParseError)} onClick={reviewSave}>{t('config_management.actions.save')}</button>
            </div>
          )}
        </footer>
      )}
      {pending !== null && (
        <Dialog
          className="config-dialog mock-config-diff-dialog"
          title={t('config_management.diff.title')}
          onClose={() => setPending(null)}
          actions={<>
            <button type="button" className="secondary-button" onClick={() => setPending(null)}>{appText('common.cancel')}</button>
            <button type="button" className="primary-button" disabled={busy} onClick={() => void confirmSave()}>{t('config_management.diff.confirm')}</button>
          </>}
        >
          {pending.fields.length > 0 && <p role="alert">{messages.connectionWarning} {pending.fields.join(', ')}</p>}
          {pending.removesAllKeys && <p role="alert">{appText('config.keys.deleteAllWarning')}</p>}
          {remarkDraft.size > 0 && <p>{messages.remarksChange}</p>}
          {pending.yaml !== saved && <YamlDiffView before={saved} after={pending.yaml} />}
        </Dialog>
      )}
      {confirmationDialog}
    </section>
  );
}
