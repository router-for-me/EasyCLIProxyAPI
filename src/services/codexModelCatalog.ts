import { invokeAgentCommand as invoke } from './agents';
import type { MessageKey } from '../i18n/resources';

export const codexReasoningEfforts = ['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max', 'ultra', 'persistent'] as const;
export type CodexReasoningEffort = typeof codexReasoningEfforts[number];
export const codexMultiAgentVersions = ['v2', 'v3', 'v1', 'disabled'] as const;
export type CodexReasoningLevel = { effort: CodexReasoningEffort; description: string };

export type CodexModelConfiguration = {
  display_name: string; description: string | null; base_instructions: string;
  context_window: number; max_context_window: number; effective_context_window_percent: number;
  auto_compact_token_limit: number | null; default_reasoning_level: CodexReasoningEffort | null;
  supported_reasoning_levels: CodexReasoningLevel[]; input_modalities: Array<'text' | 'image' | 'audio'>;
  visibility: 'list' | 'hide' | 'none'; supports_parallel_tool_calls: boolean;
  supports_search_tool: boolean; multi_agent_version?: string | null;
};

export type CodexCatalogEditorModel = {
  slug: string; hasOfficialTemplate: boolean; contextSource: 'client' | 'configuration' | 'template';
  customized: boolean; configuration: CodexModelConfiguration; defaults: CodexModelConfiguration;
};
export type CodexCatalogEditorSnapshot = { defaultAutoReviewModel?: string | null; defaultOrder?: string[]; revision: string; models: CodexCatalogEditorModel[] };
export type CodexCatalogEditorSaveResult = { snapshot: CodexCatalogEditorSnapshot; synchronizationError: string | null };

const SCALAR_KEYS = [
  'display_name', 'description', 'base_instructions', 'context_window', 'max_context_window',
  'effective_context_window_percent', 'auto_compact_token_limit', 'default_reasoning_level',
  'visibility', 'supports_parallel_tool_calls', 'supports_search_tool', 'multi_agent_version',
] as const;

export function moveCodexModel<T>(models: T[], from: number, to: number): T[] {
  if (from === to || from < 0 || to < 0 || from >= models.length || to >= models.length) return models;
  const next = [...models];
  next.splice(to, 0, next.splice(from, 1)[0]);
  return next;
}

export const hasCodexModelOrderChanged = (models: Array<{ slug: string }>, baseline: Array<{ slug: string }>): boolean =>
  models.length !== baseline.length || models.some((m, i) => m.slug !== baseline[i]?.slug);

export function orderCodexModelsBySlugs<T extends { slug: string }>(models: T[], order: string[]): T[] {
  if (!order.length) return models;
  const rank = new Map(order.map((slug, i) => [slug, i]));
  return [...models].sort((a, b) => (rank.get(a.slug) ?? Number.MAX_SAFE_INTEGER) - (rank.get(b.slug) ?? Number.MAX_SAFE_INTEGER));
}

export const codexContextSourceHint = (m: CodexCatalogEditorModel): MessageKey =>
  m.configuration.context_window !== m.defaults.context_window || m.configuration.max_context_window !== m.defaults.max_context_window
    ? 'agents.catalog.contextSource.customized'
    : `agents.catalog.contextSource.${m.contextSource ?? 'template'}`;

export const cloneCodexModelConfiguration = (c: CodexModelConfiguration): CodexModelConfiguration => ({
  ...c, supported_reasoning_levels: c.supported_reasoning_levels.map((l) => ({ ...l })), input_modalities: [...c.input_modalities],
});

export const sameCodexModelConfiguration = (a: CodexModelConfiguration, b: CodexModelConfiguration): boolean =>
  SCALAR_KEYS.every((k) => Object.is(a[k], b[k]))
  && a.input_modalities.join(',') === b.input_modalities.join(',')
  && a.supported_reasoning_levels.length === b.supported_reasoning_levels.length
  && a.supported_reasoning_levels.every((l, i) => l.effort === b.supported_reasoning_levels[i].effort && l.description === b.supported_reasoning_levels[i].description);

export const codexMultiAgentVersionOptions = (...values: Array<string | null | undefined>): string[] =>
  [...new Set([...codexMultiAgentVersions, ...values.filter((v): v is string => Boolean(v))])];

export function toggleCodexReasoningLevel(
  config: CodexModelConfiguration, effort: CodexReasoningEffort, enabled: boolean, defaults: CodexReasoningLevel[],
): CodexModelConfiguration {
  const levels = new Map(config.supported_reasoning_levels.map((l) => [l.effort, l]));
  if (enabled) levels.set(effort, levels.get(effort) ?? defaults.find((l) => l.effort === effort) ?? { effort, description: `${effort} reasoning effort` });
  else levels.delete(effort);
  const supported = codexReasoningEfforts.flatMap((l) => (levels.has(l) ? [{ ...levels.get(l)! }] : []));
  const cur = config.default_reasoning_level;
  const nextDefault = cur && !levels.has(cur) ? (levels.has('medium') ? 'medium' : supported[0]?.effort ?? null) : cur;
  return { ...config, supported_reasoning_levels: supported, default_reasoning_level: nextDefault };
}

export function setCodexModelsVisibility(models: CodexCatalogEditorModel[], targetSlugs: Iterable<string>, visibility: 'list' | 'hide'): CodexCatalogEditorModel[] {
  const targets = new Set(targetSlugs);
  return models.map((m) => (targets.has(m.slug) && m.configuration.visibility !== visibility ? { ...m, configuration: { ...m.configuration, visibility } } : m));
}

export function validateCodexModelConfiguration(c: CodexModelConfiguration): MessageKey | null {
  if (!c.base_instructions.trim()) return 'agents.catalog.invalidPrompt';
  if (!c.display_name.trim() || c.display_name.length > 4_000 || (c.description?.length ?? 0) > 4_000) return 'agents.catalog.invalidText';
  if (![c.context_window, c.max_context_window].every((v) => Number.isSafeInteger(v) && v > 0)) return 'agents.catalog.invalidContext';
  if (c.max_context_window < c.context_window) return 'agents.catalog.invalidMaximum';
  if (!Number.isInteger(c.effective_context_window_percent) || c.effective_context_window_percent < 1 || c.effective_context_window_percent > 100) return 'agents.catalog.invalidPercent';
  if (c.auto_compact_token_limit !== null && (!Number.isSafeInteger(c.auto_compact_token_limit) || c.auto_compact_token_limit < 1 || c.auto_compact_token_limit > c.context_window)) return 'agents.catalog.invalidCompact';
  const levels = c.supported_reasoning_levels.map((l) => l.effort);
  if (new Set(levels).size !== levels.length || levels.some((l) => !codexReasoningEfforts.includes(l))
    || (c.default_reasoning_level !== null && !levels.includes(c.default_reasoning_level))) return 'agents.catalog.invalidReasoning';
  return c.input_modalities.length ? null : 'agents.catalog.invalidModalities';
}

export const getCodexModelCatalogEditor = (): Promise<CodexCatalogEditorSnapshot> => invoke('get_codex_model_catalog_editor');
export const saveCodexModelCatalogEditor = (args: {
  request: { revision: string; review_model?: { model: string | null }; models: { slug: string; configuration: CodexModelConfiguration }[] };
}): Promise<CodexCatalogEditorSaveResult> => invoke('save_codex_model_catalog_editor', args);
