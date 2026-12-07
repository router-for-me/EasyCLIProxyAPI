import type { ModelOption } from './modelService';

const normalized = (value: string) => value.trim().toLocaleLowerCase();

const matchScore = (model: ModelOption, query: string): number => {
  if (!query) return 10;
  const name = normalized(model.name);
  const alias = normalized(model.alias ?? '');
  if (name === query) return 0;
  if (alias === query) return 1;
  if (name.startsWith(query)) return 2;
  if (alias.startsWith(query)) return 3;
  if (name.includes(query)) return 4;
  if (alias.includes(query)) return 5;
  return Number.POSITIVE_INFINITY;
};

export function filterAgentModels(models: ModelOption[], search: string): ModelOption[] {
  const query = normalized(search);
  return models
    .map((model, index) => ({ model, index, score: matchScore(model, query) }))
    .filter((item) => Number.isFinite(item.score))
    .sort((l, r) => l.score - r.score || l.model.name.localeCompare(r.model.name, undefined, { sensitivity: 'base' }) || l.index - r.index)
    .map((item) => item.model);
}

export const filterAgentModelsByAlias = (models: ModelOption[], aliasesOnly: boolean): ModelOption[] =>
  models.filter((model) => Boolean(model.isAlias) === aliasesOnly);

export function resolveAgentModelForAliasMode(models: ModelOption[], current: string, aliasesOnly: boolean): string {
  const candidates = filterAgentModelsByAlias(models, aliasesOnly);
  const selected = findAgentModel(models, current);
  if (selected && candidates.some((c) => normalized(c.name) === normalized(selected.name))) return selected.name;
  if (selected && aliasesOnly) {
    const alias = candidates.find((c) => normalized(c.alias ?? '') === normalized(selected.name));
    if (alias) return alias.name;
  }
  if (selected?.isAlias && !aliasesOnly) {
    const original = candidates.find((c) => normalized(c.name) === normalized(selected.alias ?? ''));
    if (original) return original.name;
  }
  return candidates[0]?.name ?? '';
}

export function hasExactAgentModel(models: ModelOption[], value: string): boolean {
  const query = normalized(value);
  return Boolean(query) && models.some((m) => normalized(m.name) === query || normalized(m.alias ?? '') === query);
}

export const agentModelAlias = (models: ModelOption[], value: string): string =>
  findAgentModel(models, value)?.alias ?? '';

export function findAgentModel(models: ModelOption[], value: string): ModelOption | null {
  const query = normalized(value);
  return query ? models.find((m) => normalized(m.name) === query) ?? null : null;
}

export const resolveAgentModelSelection = (models: ModelOption[], previous: string): string =>
  findAgentModel(models, previous)?.name ?? (previous.trim() || models[0]?.name.trim() || '');
