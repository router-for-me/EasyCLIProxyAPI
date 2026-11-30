'use strict';

const fs = require('node:fs');
const { reasoningVariants } = require('./reasoning.cjs');

const MODEL_PREFIX = 'ecpa-ext-';
const SLOT_FIRST = 1200;
const SLOT_LAST = 1650;
const DEFAULT_CONTEXT_TOKENS = 512000;
const MIN_CONTEXT_TOKENS = 8000;
const MAX_CONTEXT_TOKENS = 10000000;
const OUTPUT_TOKENS = 32768;
const HOST_OUTPUT_RESERVE = 40000;
const GPT_OUTPUT_TOKENS = 128000;

function outputTokensFor(connection, contextTokens) {
  const limit = /^gpt-([5-9]|\d{2,})/i.test(connection.model) ? GPT_OUTPUT_TOKENS : OUTPUT_TOKENS;
  return Math.min(limit, Math.floor(contextTokens / 2));
}

function groupId(connection) {
  return MODEL_PREFIX + connection.id.replace(/-/g, '').slice(0, 12);
}

function title(text) {
  return text.charAt(0).toUpperCase() + text.slice(1);
}

function variantsFor(connection) {
  const group = groupId(connection);
  const suffix = connection.source === 'cpa' ? 'CPA' : new URL(connection.baseUrl).host;
  const label = connection.displayName
    ? `${connection.displayName} · ${suffix}`
    : `${connection.model} · ${suffix}`;
  const efforts = reasoningVariants(connection).slice(1).map(option => option.effort);
  const contextTokens = connection.contextTokens || DEFAULT_CONTEXT_TOKENS;
  const base = {
    connectionId: connection.id,
    contextTokens,
    outputTokens: outputTokensFor(connection, contextTokens),
    supportsImages: connection.supportsImages !== false,
  };
  if (!efforts.length) return { group, label, efforts, variants: [{ id: group, label, ...base }] };
  return {
    group, label, efforts,
    variants: efforts.map(effort => ({
      id: `${group}-${effort}`, label: `${label} (${title(effort)})`, ...base, effort,
    })),
  };
}

class SlotTable {
  constructor(file) {
    this.file = file;
    this.slots = file && fs.existsSync(file) ? JSON.parse(fs.readFileSync(file, 'utf8')) : {};
  }

  // Reserve surviving bindings before assigning new ones, reclaiming removed entries.
  assign(ids, reserved) {
    const taken = new Set(reserved);
    const next = {};
    let changed = ids.length !== Object.keys(this.slots).length;
    for (const id of ids) {
      const slot = this.slots[id];
      if (slot === undefined || taken.has(slot)) continue;
      next[id] = slot;
      taken.add(slot);
    }
    let free = SLOT_FIRST;
    for (const id of ids) {
      if (next[id] !== undefined) continue;
      while (taken.has(free)) free++;
      if (free > SLOT_LAST) throw new Error('外部模型编号已用完。');
      next[id] = free++;
      changed = true;
    }
    if (changed && this.file) {
      fs.writeFileSync(this.file + '.tmp', JSON.stringify(next), { mode: 0o600 });
      fs.renameSync(this.file + '.tmp', this.file);
    }
    this.slots = next;
    return next;
  }
}

function placeholderNumber(value) {
  const match = /^MODEL_PLACEHOLDER_M(\d+)$/.exec(value || '');
  return match ? Number(match[1]) : undefined;
}

function catalogueEntry(variant, slot) {
  return {
    displayName: variant.label,
    model: `MODEL_PLACEHOLDER_M${slot}`,
    apiProvider: 'API_PROVIDER_GOOGLE_GEMINI',
    modelProvider: 'MODEL_PROVIDER_GOOGLE',
    supportsImages: variant.supportsImages !== false,
    supportsThinking: Boolean(variant.effort),
    recommended: true,
    maxTokens: variant.contextTokens + Math.max(variant.outputTokens, HOST_OUTPUT_RESERVE),
    maxOutputTokens: variant.outputTokens,
    quotaInfo: { remainingFraction: 1 },
  };
}

function injectCatalogue(catalogue, connections, slotTable) {
  const official = catalogue.models || {};
  const reserved = Object.values(official).map(entry => placeholderNumber(entry.model)).filter(Number.isInteger);
  const groups = connections.map(variantsFor).filter(group => {
    const clash = group.variants.some(variant => variant.id in official) || group.group in (catalogue.groupedModels || {});
    if (clash) console.error(`外部模型 ${group.label} 与官方模型重名，已跳过。`);
    return !clash;
  });
  const variants = groups.flatMap(group => group.variants);
  const ids = variants.map(variant => variant.id);
  const slots = slotTable.assign(ids, reserved);
  if (!variants.length) return { catalogue, variants: new Map() };
  const models = { ...official };
  for (const variant of variants) models[variant.id] = catalogueEntry(variant, slots[variant.id]);
  const groupedModels = { ...catalogue.groupedModels };
  for (const group of groups.filter(item => item.efforts.length)) {
    groupedModels[group.group] = {
      displayName: group.label,
      supportedThinkingLevels: group.efforts.map(effort => ({ thinkingSuffix: effort, thinkingDisplayName: title(effort) })),
    };
  }
  const agentModelSorts = (catalogue.agentModelSorts || []).map(sort => {
    const [first, ...rest] = sort.groups || [];
    return { ...sort, groups: [{ ...first, modelIds: [...(first?.modelIds || []), ...ids] }, ...rest] };
  });
  return {
    catalogue: { ...catalogue, models, groupedModels, agentModelSorts },
    variants: new Map(variants.map(variant => [variant.id, variant])),
  };
}

function resolveVariant(modelId, connections) {
  if (!modelId?.startsWith(MODEL_PREFIX)) return undefined;
  for (const connection of connections) {
    const variant = variantsFor(connection).variants.find(item => item.id === modelId);
    if (variant) return variant;
  }
  return undefined;
}

function contextTokensOf(value) {
  const number = Number(value);
  return Number.isInteger(number) && number >= MIN_CONTEXT_TOKENS && number <= MAX_CONTEXT_TOKENS ? number : undefined;
}

module.exports = {
  DEFAULT_CONTEXT_TOKENS, MODEL_PREFIX, SlotTable, contextTokensOf, injectCatalogue, resolveVariant, variantsFor,
};
