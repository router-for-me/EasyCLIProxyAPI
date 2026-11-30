import type { UsageRecord } from './usage';
import { usageClientAgent, type ClientAgent } from './clientAgent';
import { normalizeAuthFileCooldowns, cooldownRemainingSeconds, type AuthFileCooldownSnapshot } from './authFileHealth';
import { isRecord, readBoolean, readString } from './managementApi';
import { usageProviderDetails } from './usageProvider';

export const ROUTING_WINDOW_MS = 60_000;
export const MAX_DRAWN_MODELS = 4;
export const MAX_DRAWN_TARGETS = 4;
export type RoutingCooldown = { id: string; name: string; provider: string; snapshot: AuthFileCooldownSnapshot };
export type RoutingCredential = { id: string; name: string; provider: string; disabled: boolean; unavailable: boolean };
export type RoutingNode = { id: string; name: string; count: number; failures: number; latency: number; latestAt: number; failed: boolean; provider?: string; cooldown?: RoutingCooldown };
export type RoutingAgent = RoutingNode & { client: ClientAgent };
export type RoutingTarget = RoutingNode & { agentId?: string; model?: string; routeProvider?: string; credentialId: string };
export type RoutingEdge = { id: string; agentId: string; targetId: string; count: number; failed: boolean };
export const routingRecordId = (record: UsageRecord) => record.row_id || record.id;
/** Requested model, plus the served model when a router or alias changed it (e.g. `cpa-opus → claude-haiku-4-5`). */
export const routingModelLabel = (record: UsageRecord) => {
  const requested = record.alias?.trim() || record.model?.trim() || '—';
  const served = record.model?.trim();
  return served && served !== requested ? `${requested} → ${served}` : requested;
};
export const routingModelId = (record: UsageRecord) => `model:${routingModelLabel(record)}`;
export const routingTargetId = (record: UsageRecord) => record.auth_index?.trim()
  ? `auth:${record.auth_index.trim()}` : `provider:${JSON.stringify([record.provider, record.source_display || ''])}`;
export const routingAgentId = (record: UsageRecord) => `agent:${usageClientAgent(record).id}`;
export const routingDestinationId = (record: UsageRecord) => `route:${JSON.stringify([routingAgentId(record), routingModelId(record), record.provider || '', routingTargetId(record)])}`;
export const routingFinishedAt = (record: UsageRecord) => Date.parse(record.timestamp) + Math.max(0, record.latency_ms || 0);

export function routingCooldowns(payload: unknown, now: number): RoutingCooldown[] {
  if (!isRecord(payload) || !Array.isArray(payload.files)) throw new Error('Invalid credential response');
  return payload.files.filter(isRecord).flatMap(file => {
    const authIndex = readString(file, 'auth_index');
    const snapshot = normalizeAuthFileCooldowns(file.cooldowns, now, readString(payload, 'observed_at'));
    if (!authIndex || !snapshot?.records?.length) return [];
    return [{ id: `auth:${authIndex}`, name: readString(file, 'name'), provider: readString(file, 'provider', 'type'), snapshot }];
  });
}

export function routingCooldownSeconds(cooldown: RoutingCooldown, now: number) {
  return Math.max(0, ...(cooldown.snapshot.records ?? []).map(record => cooldownRemainingSeconds(record, cooldown.snapshot.receivedAtMs, now)));
}

export function routingCredentials(payload: unknown): RoutingCredential[] {
  if (!isRecord(payload) || !Array.isArray(payload.files)) throw new Error('Invalid credential response');
  return [...new Map(payload.files.filter(isRecord).flatMap(file => {
    const authIndex = readString(file, 'auth_index').trim();
    if (!authIndex) return [];
    return [{ id: `auth:${authIndex}`, name: readString(file, 'name'), provider: readString(file, 'provider', 'type'),
      disabled: readBoolean(file, 'disabled') || readString(file, 'status') === 'disabled',
      unavailable: readBoolean(file, 'unavailable') || readString(file, 'status') === 'error' }];
  }).map(credential => [credential.id, credential])).values()];
}

export function buildLiveRouting(records: UsageRecord[], cooldowns: RoutingCooldown[], now: number, credentials: RoutingCredential[] = []) {
  const recent = [...new Map(records.map(record => [routingRecordId(record), record])).values()]
    .filter(record => routingFinishedAt(record) >= now - ROUTING_WINDOW_MS && routingFinishedAt(record) <= now + 5000);
  const agents = new Map<string, RoutingAgent>();
  const targets = new Map<string, RoutingTarget>();
  const routes = new Map<string, RoutingEdge>();
  const inventory = new Map(credentials.map(credential => [credential.id, credential]));
  const cooling = new Map(cooldowns.filter(cooldown => routingCooldownSeconds(cooldown, now) > 0).map(cooldown => [cooldown.id, cooldown]));
  const add = (node: RoutingNode, record: UsageRecord) => {
    node.latency = (node.latency * node.count + record.latency_ms) / (node.count + 1);
    node.count += 1;
    if (record.failed && !record.canceled) node.failures += 1;
    const finished = routingFinishedAt(record);
    if (finished > node.latestAt) {
      node.latestAt = finished;
      node.failed = record.failed && !record.canceled;
    } else if (finished === node.latestAt) {
      // Completion times have millisecond precision: a tied failure stays visible.
      node.failed ||= record.failed && !record.canceled;
    }
  };
  const blank = (id: string, name: string): RoutingNode => ({ id, name, count: 0, failures: 0, latency: 0, latestAt: -Infinity, failed: false });
  for (const record of recent) {
    const agentId = routingAgentId(record);
    const targetId = routingDestinationId(record);
    const credentialId = routingTargetId(record);
    const credential = inventory.get(credentialId);
    const cooldown = cooling.get(credentialId);
    const client = usageClientAgent(record);
    const agent = agents.get(agentId) ?? { ...blank(agentId, client.name || ''), client };
    const target = targets.get(targetId) ?? {
      ...blank(targetId, credential?.name || record.source_display || cooldown?.name || record.provider || '—'),
      agentId, model: routingModelLabel(record), routeProvider: record.provider || '', credentialId,
      provider: record.provider || credential?.provider || cooldown?.provider, cooldown,
    };
    add(agent, record);
    add(target, record);
    agents.set(agentId, agent);
    targets.set(targetId, target);
    routes.set(targetId, { id: targetId, agentId, targetId, count: target.count, failed: target.failed });
  }
  // Cooling inventory without a recorded route is not attributed to an invented client or model.
  const recordedCredentials = new Set([...targets.values()].map(target => target.credentialId));
  for (const cooldown of cooling.values()) {
    if (recordedCredentials.has(cooldown.id)) continue;
    const credential = inventory.get(cooldown.id);
    const id = `cooldown:${cooldown.id}`;
    targets.set(id, { ...blank(id, credential?.name || cooldown.name || cooldown.provider), credentialId: cooldown.id,
      provider: credential?.provider || cooldown.provider, cooldown });
  }
  const selectedAgents = [...agents.values()].sort((a, b) => a.id.localeCompare(b.id));
  const selectedTargets = [...targets.values()].sort((a, b) => (a.agentId || '').localeCompare(b.agentId || '') || a.id.localeCompare(b.id));
  const ready = credentials.filter(credential => !credential.disabled && !credential.unavailable && !cooling.has(credential.id)).length;
  return { agents: selectedAgents, targets: selectedTargets, routes: [...routes.values()], records: recent,
    metrics: { flows: routes.size, requests: recent.length, latency: recent.length ? recent.reduce((total, record) => total + record.latency_ms, 0) / recent.length : null,
      qps: recent.length / (ROUTING_WINDOW_MS / 1000), failures: recent.filter(record => record.failed && !record.canceled).length, ready, cooling: cooling.size },
    hidden: false };
}

export interface RoutingFlowAttempt {
  record: UsageRecord;
  targetId: string;
  latencyMs: number;
  failed: boolean;
}

export interface RoutingFlowRoute {
  key: string;
  requestId?: string;
  modelId: string;
  attempts: RoutingFlowAttempt[];
  finishedAtMs: number;
  isFailed: boolean;
  isRerouted: boolean;
}

export interface RoutingModelSummary {
  id: string;
  name: string;
  provider: string;
  requests: number;
  failures: number;
  latencyMs: number;
  lastAtMs: number;
}

export interface RoutingTargetSummary {
  id: string;
  title: string;
  credential: string;
  iconHint: string;
  attempts: number;
  failures: number;
  latencyMs: number;
  lastAtMs: number;
  cooldown?: RoutingCooldown;
}

export interface RoutingTopology {
  models: RoutingModelSummary[];
  targets: RoutingTargetSummary[];
  routes: RoutingFlowRoute[];
  requests: number;
  attempts: number;
  failures: number;
  hiddenModels: number;
  hiddenTargets: number;
}

function resolveRoutingProviderLabel(rawProvider: string, authType = ''): string {
  const trimmed = rawProvider.trim();
  if (!trimmed) return '';
  const stripped = trimmed.replace(/-(?:oauth|api-key|apikey|api)$/i, '');
  const extraLabels: Record<string, string> = {
    deepseek: 'DeepSeek',
    kimi: 'Kimi',
    devin: 'Devin',
    copilot: 'GitHub Copilot',
    zai: 'Z.ai',
  };
  const baseKey = stripped.toLowerCase();
  if (extraLabels[baseKey]) return extraLabels[baseKey];
  const resolved = usageProviderDetails(stripped, authType).name;
  return resolved !== '—' ? resolved : trimmed;
}

export function groupRoutingRoutes(records: readonly UsageRecord[]): RoutingFlowRoute[] {
  const active = records.filter((record) => !record.canceled);
  const groups = new Map<string, UsageRecord[]>();
  for (const record of active) {
    const reqId = record.request_id?.trim();
    const key = reqId ? `req:${reqId}` : `rec:${routingRecordId(record)}`;
    const group = groups.get(key);
    if (group) group.push(record);
    else groups.set(key, [record]);
  }
  const routes: RoutingFlowRoute[] = [];
  for (const [key, items] of groups) {
    items.sort(
      (left, right) =>
        Date.parse(left.timestamp) - Date.parse(right.timestamp) ||
        routingFinishedAt(left) - routingFinishedAt(right) ||
        routingRecordId(left).localeCompare(routingRecordId(right), 'en', { numeric: true }),
    );
    const last = items[items.length - 1];
    routes.push({
      key,
      requestId: items[0].request_id?.trim() || undefined,
      modelId: routingModelId(items[0]),
      attempts: items.map((record) => ({
        record,
        targetId: routingTargetId(record),
        latencyMs: Math.max(0, record.latency_ms || 0),
        failed: Boolean(record.failed && !record.canceled),
      })),
      finishedAtMs: routingFinishedAt(last),
      isFailed: Boolean(last.failed && !last.canceled),
      isRerouted: items.length > 1,
    });
  }
  return routes.sort((left, right) => right.finishedAtMs - left.finishedAtMs);
}

export function buildRoutingTopology(
  records: readonly UsageRecord[],
  cooldowns: readonly RoutingCooldown[],
  now: number,
  credentials: readonly RoutingCredential[] = [],
): RoutingTopology {
  const recent = [...new Map(records.map((record) => [routingRecordId(record), record])).values()].filter(
    (record) => routingFinishedAt(record) >= now - ROUTING_WINDOW_MS && routingFinishedAt(record) <= now + 5000,
  );
  const routes = groupRoutingRoutes(recent);
  const inventory = new Map(credentials.map((credential) => [credential.id, credential]));
  const cooling = new Map(
    cooldowns.filter((cooldown) => routingCooldownSeconds(cooldown, now) > 0).map((cooldown) => [cooldown.id, cooldown]),
  );

  const modelMap = new Map<string, RoutingModelSummary & { latencyTotal: number }>();
  for (const route of routes) {
    const last = route.attempts[route.attempts.length - 1].record;
    const modelName = routingModelLabel(route.attempts[0].record);
    const existing = modelMap.get(route.modelId);
    if (!existing) {
      modelMap.set(route.modelId, {
        id: route.modelId,
        name: modelName,
        provider: last.provider || modelName,
        requests: 1,
        failures: route.isFailed ? 1 : 0,
        latencyMs: Math.round(Math.max(0, last.latency_ms || 0)),
        lastAtMs: route.finishedAtMs,
        latencyTotal: Math.max(0, last.latency_ms || 0),
      });
    } else {
      existing.requests += 1;
      existing.failures += route.isFailed ? 1 : 0;
      existing.lastAtMs = Math.max(existing.lastAtMs, route.finishedAtMs);
      existing.latencyTotal += Math.max(0, last.latency_ms || 0);
      existing.latencyMs = Math.round(existing.latencyTotal / existing.requests);
    }
  }

  const targetMap = new Map<string, RoutingTargetSummary & { latencyTotal: number; sortKey: string }>();
  for (const record of recent) {
    if (record.canceled) continue;
    const targetId = routingTargetId(record);
    const finished = routingFinishedAt(record);
    const credential = inventory.get(targetId);
    const cooldown = cooling.get(targetId);
    const rawProvider = credential?.provider || record.provider || cooldown?.provider || '';
    const title = resolveRoutingProviderLabel(rawProvider, record.auth_type) || credential?.name || record.source_display || '—';
    const credLabel = credential?.name || record.source_display || cooldown?.name || '';
    const existing = targetMap.get(targetId);
    const latency = Math.max(0, record.latency_ms || 0);
    if (!existing) {
      targetMap.set(targetId, {
        id: targetId,
        title,
        credential: credLabel !== title ? credLabel : record.alias?.trim() || record.model?.trim() || '',
        iconHint: rawProvider || title,
        attempts: 1,
        failures: record.failed && !record.canceled ? 1 : 0,
        latencyMs: Math.round(latency),
        lastAtMs: finished,
        cooldown,
        latencyTotal: latency,
        sortKey: `${rawProvider}\u0000${targetId}`,
      });
    } else {
      existing.attempts += 1;
      existing.failures += record.failed && !record.canceled ? 1 : 0;
      existing.latencyTotal += latency;
      existing.latencyMs = Math.round(existing.latencyTotal / existing.attempts);
      if (finished >= existing.lastAtMs) {
        existing.lastAtMs = finished;
        existing.title = title;
        if (credLabel && credLabel !== title) existing.credential = credLabel;
      }
      existing.cooldown = cooldown;
    }
  }

  for (const cooldown of cooling.values()) {
    if (targetMap.has(cooldown.id)) continue;
    const credential = inventory.get(cooldown.id);
    const rawProvider = credential?.provider || cooldown.provider || '';
    const title = resolveRoutingProviderLabel(rawProvider) || credential?.name || cooldown.name || '—';
    const credLabel = credential?.name || cooldown.name || '';
    targetMap.set(cooldown.id, {
      id: cooldown.id,
      title,
      credential: credLabel !== title ? credLabel : '',
      iconHint: rawProvider || title,
      attempts: 0,
      failures: 0,
      latencyMs: 0,
      lastAtMs: 0,
      cooldown,
      latencyTotal: 0,
      sortKey: `${rawProvider}\u0000${cooldown.id}`,
    });
  }

  const byVolume = <T extends { lastAtMs: number }>(count: (value: T) => number) => (left: T, right: T) =>
    count(right) - count(left) || right.lastAtMs - left.lastAtMs;

  const drawnModels = [...modelMap.values()]
    .sort(byVolume((item) => item.requests))
    .slice(0, MAX_DRAWN_MODELS)
    .sort((left, right) => left.name.localeCompare(right.name))
    .map(({ latencyTotal: _latencyTotal, ...row }) => row);

  const sortedTargets = [...targetMap.values()].sort(byVolume((item) => item.attempts));
  const drawnTargets = [
    ...sortedTargets.filter((item) => Boolean(item.cooldown)),
    ...sortedTargets.filter((item) => !item.cooldown),
  ]
    .slice(0, MAX_DRAWN_TARGETS)
    .sort((left, right) => left.sortKey.localeCompare(right.sortKey))
    .map(({ latencyTotal: _latencyTotal, sortKey: _sortKey, ...target }) => target);

  return {
    models: drawnModels,
    targets: drawnTargets,
    routes,
    requests: routes.length,
    attempts: recent.filter((record) => !record.canceled).length,
    failures: routes.filter((route) => route.isFailed).length,
    hiddenModels: Math.max(0, modelMap.size - drawnModels.length),
    hiddenTargets: Math.max(0, targetMap.size - drawnTargets.length),
  };
}

export function formatRoutingCooldownShort(seconds: number): { value: number; unit: 's' | 'min' | 'h' } {
  const clamped = Math.max(1, Math.ceil(seconds));
  if (clamped < 120) return { value: clamped, unit: 's' };
  const minutes = Math.ceil(clamped / 60);
  if (minutes < 120) return { value: minutes, unit: 'min' };
  return { value: Math.ceil(minutes / 60), unit: 'h' };
}

export function topologyFromLiveView(
  view: ReturnType<typeof buildLiveRouting>,
  now: number,
): RoutingTopology {
  const cooldownMap = new Map<string, RoutingCooldown>();
  const credentialMap = new Map<string, RoutingCredential>();
  for (const target of view.targets) {
    if (target.cooldown) {
      cooldownMap.set(target.cooldown.id, target.cooldown);
    }
    if (target.credentialId && !credentialMap.has(target.credentialId)) {
      credentialMap.set(target.credentialId, {
        id: target.credentialId,
        name: target.name,
        provider: target.provider || '',
        disabled: false,
        unavailable: false,
      });
    }
  }
  return buildRoutingTopology(
    view.records,
    [...cooldownMap.values()],
    now,
    [...credentialMap.values()],
  );
}
