import { cooldownRemainingSeconds, normalizeAuthFileCooldowns, type AuthFileCooldownSnapshot } from './authFileHealth';
import { usageClientAgent, type ClientAgent } from './clientAgent';
import { isRecord, readBoolean, readString } from './managementApi';
import type { UsageRecord } from './usage';
import { usageProviderDetails } from './usageProvider';

export const ROUTING_WINDOW_MS = 60_000;
export const MAX_DRAWN_PER_STAGE = 4;
export const MAX_DRAWN_MODELS = MAX_DRAWN_PER_STAGE;
export const MAX_DRAWN_TARGETS = MAX_DRAWN_PER_STAGE;

export type RoutingCooldown = { id: string; name: string; provider: string; snapshot: AuthFileCooldownSnapshot };
export type RoutingCredential = { id: string; name: string; provider: string; disabled: boolean; unavailable: boolean };
export type RoutingNode = { id: string; name: string; count: number; failures: number; latency: number; latestAt: number; failed: boolean; provider?: string; cooldown?: RoutingCooldown };
export type RoutingAgent = RoutingNode & { client: ClientAgent };
export type RoutingTarget = RoutingNode & { agentId?: string; model?: string; routeProvider?: string; credentialId: string };
export type RoutingEdge = { id: string; agentId: string; targetId: string; count: number; failed: boolean };
export type RoutingStage = 'client' | 'model' | 'target';
export interface RoutingFlowAttempt { record: UsageRecord; targetId: string; latencyMs: number; failed: boolean }
export interface RoutingFlowRoute { key: string; requestId?: string; clientId: string; modelId: string; attempts: RoutingFlowAttempt[]; finishedAtMs: number; isFailed: boolean; isRerouted: boolean }
type CoolingRoute = { model: string; target: string; reason: string; untilAtMs: number };
export interface RoutingTopologyNode {
  id: string; stage: RoutingStage; name: string; meta: string; iconHint: string; clientId?: ClientAgent['id'];
  coolingRoutes?: Map<string, CoolingRoute>;
  sortKey: string; count: number; failures: number; latencyMs: number; lastAtMs: number; cooldown?: RoutingCooldown;
}
export interface RoutingTopologyEdge { id: string; from: string; to: string; count: number }
export interface RoutingTopology {
  clients: RoutingTopologyNode[]; models: RoutingTopologyNode[]; targets: RoutingTopologyNode[];
  edges: RoutingTopologyEdge[]; routes: RoutingFlowRoute[]; requests: number; attempts: number; failures: number; hidden: Record<RoutingStage, number>;
}
export type RoutingCooldownCause = 'quota' | 'rate_limit' | 'resting';
export interface ActiveRoutingCooldown { remainingSeconds: number; untilAtMs: number; cause: RoutingCooldownCause }

export const routingRecordId = (r: UsageRecord) => r.row_id || r.id;
export const routingCallModel = (r: Pick<UsageRecord, 'alias' | 'model'>) => r.alias?.trim() || r.model?.trim() || '—';
export const routingModelId = (r: Pick<UsageRecord, 'alias' | 'model'>) => `model:${routingCallModel(r)}`;
export const routingTargetId = (r: Pick<UsageRecord, 'auth_index' | 'provider' | 'source_display'>) =>
  r.auth_index?.trim() ? `auth:${r.auth_index.trim()}` : `provider:${JSON.stringify([r.provider, r.source_display || ''])}`;
export const routingClientId = (r: Pick<UsageRecord, 'client_agent'>) => `client:${usageClientAgent(r).id}`;
export const routingAgentId = (r: Pick<UsageRecord, 'client_agent'>) => `agent:${usageClientAgent(r).id}`;
export const routingDestinationId = (r: UsageRecord) => `route:${JSON.stringify([routingAgentId(r), routingModelId(r), r.provider || '', routingTargetId(r)])}`;
export const routingFinishedAt = (r: UsageRecord) => Date.parse(r.timestamp) + Math.max(0, r.latency_ms || 0);
export const edgeIdOf = (from: string, to: string) => JSON.stringify([from, to]);

const recentWindowRecords = (records: readonly UsageRecord[], now: number) =>
  [...new Map(records.map((r) => [routingRecordId(r), r])).values()]
    .filter((r) => { const t = routingFinishedAt(r); return t >= now - ROUTING_WINDOW_MS && t <= now + 5000; });

export function routingCooldowns(payload: unknown, now: number): RoutingCooldown[] {
  if (!isRecord(payload) || !Array.isArray(payload.files)) throw new Error('Invalid credential response');
  const observedAt = readString(payload, 'observed_at');
  return payload.files.filter(isRecord).flatMap((file) => {
    const authIndex = readString(file, 'auth_index');
    const snapshot = normalizeAuthFileCooldowns(file.cooldowns, now, observedAt);
    return authIndex && snapshot?.records?.length
      ? [{ id: `auth:${authIndex}`, name: readString(file, 'name'), provider: readString(file, 'provider', 'type'), snapshot }]
      : [];
  });
}

function coolingCredentials(cooldowns: readonly RoutingCooldown[], now: number) {
  return new Map(cooldowns.filter((c) => routingActiveCooldown(c, now)).map((c) => [c.id, c]));
}

export function routingCredentials(payload: unknown): RoutingCredential[] {
  if (!isRecord(payload) || !Array.isArray(payload.files)) throw new Error('Invalid credential response');
  return [...new Map(payload.files.filter(isRecord).flatMap((file) => {
    const authIndex = readString(file, 'auth_index').trim();
    return authIndex ? [[`auth:${authIndex}`, {
      id: `auth:${authIndex}`, name: readString(file, 'name'), provider: readString(file, 'provider', 'type'),
      disabled: readBoolean(file, 'disabled') || readString(file, 'status') === 'disabled',
      unavailable: readBoolean(file, 'unavailable') || readString(file, 'status') === 'error',
    }]] as const : [];
  })).values()];
}

export function buildLiveRouting(records: UsageRecord[], cooldowns: RoutingCooldown[], now: number, credentials: RoutingCredential[] = []) {
  const recent = recentWindowRecords(records, now);
  const agents = new Map<string, RoutingAgent>();
  const targets = new Map<string, RoutingTarget>();
  const routes = new Map<string, RoutingEdge>();
  const inventory = new Map(credentials.map((c) => [c.id, c]));
  const cooling = coolingCredentials(cooldowns, now);
  const blank = (id: string, name: string): RoutingNode => ({ id, name, count: 0, failures: 0, latency: 0, latestAt: -Infinity, failed: false });
  const add = (node: RoutingNode, r: UsageRecord) => {
    node.latency = (node.latency * node.count + r.latency_ms) / (node.count + 1);
    node.count += 1;
    const failed = Boolean(r.failed && !r.canceled);
    if (failed) node.failures += 1;
    const finished = routingFinishedAt(r);
    if (finished > node.latestAt) { node.latestAt = finished; node.failed = failed; }
    else if (finished === node.latestAt) node.failed ||= failed;
  };
  for (const r of recent) {
    const [agentId, targetId, credentialId] = [routingAgentId(r), routingDestinationId(r), routingTargetId(r)];
    const [cred, cooldown, client] = [inventory.get(credentialId), cooling.get(credentialId), usageClientAgent(r)];
    const agent = agents.get(agentId) ?? { ...blank(agentId, client.name || ''), client };
    const target = targets.get(targetId) ?? {
      ...blank(targetId, cred?.name || r.source_display || cooldown?.name || r.provider || '—'),
      agentId, model: routingCallModel(r), routeProvider: r.provider || '', credentialId,
      provider: r.provider || cred?.provider || cooldown?.provider, cooldown,
    };
    add(agent, r); add(target, r);
    agents.set(agentId, agent); targets.set(targetId, target);
    routes.set(targetId, { id: targetId, agentId, targetId, count: target.count, failed: target.failed });
  }
  const recordedCreds = new Set([...targets.values()].map((t) => t.credentialId));
  for (const cooldown of cooling.values()) {
    if (recordedCreds.has(cooldown.id)) continue;
    const cred = inventory.get(cooldown.id);
    const id = `cooldown:${cooldown.id}`;
    targets.set(id, { ...blank(id, cred?.name || cooldown.name || cooldown.provider), credentialId: cooldown.id, provider: cred?.provider || cooldown.provider, cooldown });
  }
  const ready = credentials.filter((c) => !c.disabled && !c.unavailable && !cooling.has(c.id)).length;
  return {
    agents: [...agents.values()].sort((a, b) => a.id.localeCompare(b.id)),
    targets: [...targets.values()].sort((a, b) => (a.agentId || '').localeCompare(b.agentId || '') || a.id.localeCompare(b.id)),
    routes: [...routes.values()],
    records: recent, cooldowns,
    metrics: {
      flows: routes.size, requests: recent.length,
      latency: recent.length ? recent.reduce((s, r) => s + r.latency_ms, 0) / recent.length : null,
      qps: recent.length / (ROUTING_WINDOW_MS / 1000),
      failures: recent.filter((r) => r.failed && !r.canceled).length, ready, cooling: cooling.size,
    },
    hidden: false,
  };
}

export function routingActiveCooldown(cooldown: RoutingCooldown, now: number): ActiveRoutingCooldown | null {
  let bestSeconds = 0;
  let bestCause: RoutingCooldownCause = 'resting';
  for (const r of cooldown.snapshot.records ?? []) {
    if (r.scope !== 'credential') continue;
    const remaining = cooldownRemainingSeconds(r, cooldown.snapshot.receivedAtMs, now);
    if (remaining > bestSeconds) {
      bestSeconds = remaining;
      bestCause = r.reason === 'quota' || r.reason === 'credential_quota' ? 'quota' : r.reason === 'rate_limit' || r.httpStatus === 429 ? 'rate_limit' : 'resting';
    }
  }
  return bestSeconds > 0 ? { remainingSeconds: bestSeconds, untilAtMs: now + bestSeconds * 1000, cause: bestCause } : null;
}

const EXTRA_PROVIDER_LABELS: Record<string, string> = { deepseek: 'DeepSeek', kimi: 'Kimi', devin: 'Devin', copilot: 'GitHub Copilot', zai: 'Z.ai' };
function resolveRoutingProviderLabel(rawProvider: string, authType = ''): string {
  const trimmed = rawProvider.trim();
  if (!trimmed) return '';
  const stripped = trimmed.replace(/-(?:oauth|api-key|apikey|api)$/i, '');
  if (EXTRA_PROVIDER_LABELS[stripped.toLowerCase()]) return EXTRA_PROVIDER_LABELS[stripped.toLowerCase()];
  const resolved = usageProviderDetails(stripped, authType).name;
  return resolved !== '—' ? resolved : trimmed;
}

export function groupRoutingRoutes(records: readonly UsageRecord[]): RoutingFlowRoute[] {
  const groups = new Map<string, UsageRecord[]>();
  for (const r of records) {
    if (r.canceled) continue;
    const reqId = r.request_id?.trim();
    const key = reqId ? `req:${reqId}` : `rec:${routingRecordId(r)}`;
    const list = groups.get(key);
    if (list) list.push(r); else groups.set(key, [r]);
  }
  const routes: RoutingFlowRoute[] = [];
  for (const [key, items] of groups) {
    items.sort((a, b) => Date.parse(a.timestamp) - Date.parse(b.timestamp) || routingFinishedAt(a) - routingFinishedAt(b) || routingRecordId(a).localeCompare(routingRecordId(b), 'en', { numeric: true }));
    const last = items[items.length - 1];
    routes.push({
      key, requestId: items[0].request_id?.trim() || undefined,
      clientId: routingClientId(items[0]), modelId: routingModelId(items[0]),
      attempts: items.map((record) => ({ record, targetId: routingTargetId(record), latencyMs: Math.max(0, record.latency_ms || 0), failed: Boolean(record.failed && !record.canceled) })),
      finishedAtMs: routingFinishedAt(last), isFailed: Boolean(last.failed && !last.canceled), isRerouted: items.length > 1,
    });
  }
  return routes.sort((a, b) => b.finishedAtMs - a.finishedAtMs);
}

function orderColumns(columns: RoutingTopologyNode[][], edges: readonly RoutingTopologyEdge[]): RoutingTopologyNode[][] {
  const neighbours = new Map<string, string[]>();
  const link = (a: string, b: string) => { const list = neighbours.get(a); if (list) list.push(b); else neighbours.set(a, [b]); };
  for (const e of edges) { link(e.from, e.to); link(e.to, e.from); }
  const ordered = columns.map((col) => [...col].sort((a, b) => a.sortKey.localeCompare(b.sortKey)));
  const sortBy = (col: RoutingTopologyNode[], ref: RoutingTopologyNode[]) => {
    const pos = new Map(ref.map((n, i) => [n.id, i]));
    const cur = new Map(col.map((n, i) => [n.id, i]));
    const centres = new Map(col.map((n) => {
      const linked = (neighbours.get(n.id) ?? []).filter((id) => pos.has(id));
      return [n.id, linked.length ? linked.reduce((s, id) => s + pos.get(id)!, 0) / linked.length : cur.get(n.id)!];
    }));
    col.sort((a, b) => centres.get(a.id)! - centres.get(b.id)! || cur.get(a.id)! - cur.get(b.id)!);
  };
  for (let sweep = 0; sweep < 2; sweep += 1) {
    for (let i = 1; i < ordered.length; i += 1) sortBy(ordered[i], ordered[i - 1]);
    for (let i = ordered.length - 2; i >= 0; i -= 1) sortBy(ordered[i], ordered[i + 1]);
  }
  for (let i = 1; i < ordered.length; i += 1) sortBy(ordered[i], ordered[i - 1]);
  return ordered;
}

export function buildRoutingTopology(
  records: readonly UsageRecord[], cooldowns: readonly RoutingCooldown[], now: number, credentials: readonly RoutingCredential[] = [],
): RoutingTopology {
  const recent = recentWindowRecords(records, now);
  const routes = groupRoutingRoutes(recent);
  const inventory = new Map(credentials.map((c) => [c.id, c]));
  const cooling = coolingCredentials(cooldowns, now);
  const modelCooldowns = new Map<string, { reason: string; untilAtMs: number }>();
  for (const { id, snapshot } of cooldowns) {
    for (const record of snapshot.records ?? []) {
      if (record.scope !== 'model' || !record.model) continue;
      const untilAtMs = snapshot.receivedAtMs + record.remainingSeconds * 1000;
      if (untilAtMs <= now) continue;
      const key = edgeIdOf(record.model, id);
      const reason = record.httpStatus === 429 && record.reason === 'unknown' ? 'rate_limit' : record.reason;
      if (untilAtMs > (modelCooldowns.get(key)?.untilAtMs ?? 0)) modelCooldowns.set(key, { reason, untilAtMs });
    }
  }
  type Tally = { node: RoutingTopologyNode; latencyTotal: number };
  const [clientMap, modelMap, targetMap, edgeMap] = [new Map<string, Tally>(), new Map<string, Tally>(), new Map<string, Tally>(), new Map<string, RoutingTopologyEdge>()];

  const bumpEdge = (from: string, to: string) => {
    const id = edgeIdOf(from, to);
    const e = edgeMap.get(id);
    if (e) e.count += 1; else edgeMap.set(id, { id, from, to, count: 1 });
  };

  const bumpTally = (
    map: Map<string, Tally>, id: string, latencyMs: number, failed: boolean, atMs: number,
    create: () => RoutingTopologyNode, onUpdate?: (node: RoutingTopologyNode, isNewer: boolean) => void,
  ) => {
    const existing = map.get(id);
    if (!existing) { map.set(id, { node: create(), latencyTotal: latencyMs }); return; }
    const { node } = existing;
    node.count += 1;
    if (failed) node.failures += 1;
    existing.latencyTotal += latencyMs;
    node.latencyMs = Math.round(existing.latencyTotal / node.count);
    const isNewer = atMs >= node.lastAtMs;
    if (isNewer) node.lastAtMs = atMs;
    onUpdate?.(node, isNewer);
  };

  for (const route of routes) {
    const first = route.attempts[0].record;
    const last = route.attempts[route.attempts.length - 1].record;
    const routeLatency = Math.max(0, last.latency_ms || 0);
    const client = usageClientAgent(first);
    bumpTally(clientMap, route.clientId, routeLatency, route.isFailed, route.finishedAtMs, () => ({
      id: route.clientId, stage: 'client', name: client.name || '', meta: '', iconHint: client.icon || '', clientId: client.id,
      sortKey: client.id, count: 1, failures: route.isFailed ? 1 : 0, latencyMs: Math.round(routeLatency), lastAtMs: route.finishedAtMs,
    }));

    const callModel = routingCallModel(last);
    const servedModel = last.model?.trim() || '';
    const modelMeta = servedModel && servedModel !== callModel ? servedModel : '';
    bumpTally(modelMap, route.modelId, routeLatency, route.isFailed, route.finishedAtMs, () => ({
      id: route.modelId, stage: 'model', name: callModel, meta: modelMeta, iconHint: callModel || servedModel || last.provider || '',
      sortKey: callModel, count: 1, failures: route.isFailed ? 1 : 0, latencyMs: Math.round(routeLatency), lastAtMs: route.finishedAtMs,
    }), (node, isNewer) => { if (isNewer && modelMeta) node.meta = modelMeta; });

    bumpEdge(route.clientId, route.modelId);

    for (const attempt of route.attempts) {
      const { record, targetId, latencyMs, failed } = attempt;
      const [cred, cooldown] = [inventory.get(targetId), cooling.get(targetId)];
      const rawProvider = cred?.provider || record.provider || cooldown?.provider || '';
      const title = resolveRoutingProviderLabel(rawProvider, record.auth_type) || cred?.name || record.source_display || '—';
      const credLabel = cred?.name || record.source_display || cooldown?.name || '';
      const targetMeta = credLabel && credLabel !== title ? credLabel : '';
      bumpTally(targetMap, targetId, latencyMs, failed, routingFinishedAt(record), () => ({
        id: targetId, stage: 'target', name: title, meta: targetMeta, iconHint: rawProvider || title, sortKey: `${rawProvider}\u0000${targetId}`,
        count: 1, failures: failed ? 1 : 0, latencyMs: Math.round(latencyMs), lastAtMs: routingFinishedAt(record), cooldown,
      }), (node, isNewer) => {
        if (isNewer) { node.name = title; if (targetMeta) node.meta = targetMeta; }
        node.cooldown = cooldown;
      });
      if (modelCooldowns.size) {
        const node = modelMap.get(route.modelId)!.node;
        for (const model of [record.model?.trim(), record.alias?.trim()]) {
          if (!model) continue;
          const limit = modelCooldowns.get(edgeIdOf(model, targetId));
          if (!limit || (node.coolingRoutes?.get(targetId)?.untilAtMs ?? 0) >= limit.untilAtMs) continue;
          node.coolingRoutes ??= new Map();
          node.coolingRoutes.set(targetId, { ...limit, model, target: credLabel || title });
        }
      }
      bumpEdge(route.modelId, targetId);
    }
  }

  const pickDrawn = (map: Map<string, Tally>, isPinned: (n: RoutingTopologyNode) => boolean = () => false) => {
    const all = [...map.values()].map((e) => e.node).sort((a, b) => b.count - a.count || b.lastAtMs - a.lastAtMs);
    return [...all.filter(isPinned), ...all.filter((n) => !isPinned(n))].slice(0, MAX_DRAWN_PER_STAGE);
  };
  const [drawnClients, drawnModels, drawnTargets] = [pickDrawn(clientMap), pickDrawn(modelMap), pickDrawn(targetMap, (n) => Boolean(n.cooldown))];
  const isDrawn = new Set([...drawnClients, ...drawnModels, ...drawnTargets].map((n) => n.id));
  const edges = [...edgeMap.values()].filter((e) => isDrawn.has(e.from) && isDrawn.has(e.to));
  const [clients, models, targets] = orderColumns([drawnClients, drawnModels, drawnTargets], edges);

  return {
    clients, models, targets, edges, routes, requests: routes.length,
    attempts: recent.filter((r) => !r.canceled).length, failures: routes.filter((r) => r.isFailed).length,
    hidden: { client: Math.max(0, clientMap.size - drawnClients.length), model: Math.max(0, modelMap.size - drawnModels.length), target: Math.max(0, targetMap.size - drawnTargets.length) },
  };
}

export function formatRoutingCooldownShort(seconds: number): { value: number; unit: 's' | 'min' | 'h' } {
  const clamped = Math.max(1, Math.ceil(seconds));
  if (clamped < 120) return { value: clamped, unit: 's' };
  const minutes = Math.ceil(clamped / 60);
  return minutes < 120 ? { value: minutes, unit: 'min' } : { value: Math.ceil(minutes / 60), unit: 'h' };
}

export function topologyFromLiveView(view: ReturnType<typeof buildLiveRouting>, now: number): RoutingTopology {
  const credMap = new Map<string, RoutingCredential>();
  for (const t of view.targets) {
    if (t.credentialId && !credMap.has(t.credentialId)) {
      credMap.set(t.credentialId, { id: t.credentialId, name: t.name, provider: t.provider || '', disabled: false, unavailable: false });
    }
  }
  return buildRoutingTopology(view.records, view.cooldowns, now, [...credMap.values()]);
}
