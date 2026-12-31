import type { ModelOption } from './modelService';

export const ZAI_RESPONSES_BASE_URL = 'https://api.z.ai/api/v1';
export const ZAI_RESPONSES_BASE_URL_CN = 'https://open.bigmodel.cn/api/v1';
export const ZAI_REASONING_LEVELS = ['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max'] as const;

export function isZaiResponsesBaseUrl(value: string): boolean {
  const base = value.trim().replace(/\/+$/, '').toLowerCase();
  return base === ZAI_RESPONSES_BASE_URL || base === ZAI_RESPONSES_BASE_URL_CN;
}

const supportsZaiReasoning = (name: string) => /^glm-5\.(?:2|3(?:-flashx?)?|4)$/i.test(name.trim());

export function renameZaiModel(model: ModelOption, name: string): ModelOption {
  const next = { ...model, name };
  const supported = supportsZaiReasoning(name);
  if (supported === supportsZaiReasoning(model.name)) return next;
  if (supported) return next.thinking || next.config?.thinking ? next : withZaiReasoning(next, true);
  const levels = model.thinking?.levels;
  if (!Array.isArray(levels) || levels.length !== ZAI_REASONING_LEVELS.length
    || !ZAI_REASONING_LEVELS.every((level, i) => levels[i] === level)) return next;
  const thinking = { ...model.thinking };
  delete thinking.levels;
  if (Object.keys(thinking).length) next.thinking = thinking;
  else delete next.thinking;
  if (model.config) {
    next.config = { ...model.config };
    if (next.thinking) next.config.thinking = next.thinking;
    else delete next.config.thinking;
  }
  return next;
}

export function withZaiReasoning(model: ModelOption, discovered = false): ModelOption {
  if (!supportsZaiReasoning(model.name)) return model;
  // A saved model or an explicit edit can deliberately omit thinking.
  if (!discovered && ('thinking' in model || model.config?.thinking || model.config?.name === model.name)) return model;
  const thinking = { ...model.thinking, levels: [...ZAI_REASONING_LEVELS] };
  return { ...model, thinking, ...(model.config ? { config: { ...model.config, thinking } } : {}) };
}
