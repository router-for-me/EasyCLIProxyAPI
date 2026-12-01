import type { UsageRecord } from './usage';
import { usageClientAgent, type ClientAgent } from './clientAgent';
import { normalizeAuthFileCooldowns, cooldownRemainingSeconds, type AuthFileCooldownSnapshot } from './authFileHealth';
import { isRecord, readBoolean, readString } from './managementApi';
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
export const routingRecordId = (record: UsageRecord) => record.row_id || record.id;
export const routingCallModel = (record: Pick<UsageRecord, 'alias' | 'model'>) => record.alias?.trim() || record.model?.trim() || '—';
export const routingModelId = (record: Pick<UsageRecord, 'alias' | 'model'>) => `model:${routingCallModel(record)}`;
export const routingTargetId = (record: Pick<UsageRecord, 'auth_index' | 'provider' | 'source_display'>) => record.auth_index?.trim()
  ? `auth:${record.auth_index.trim()}` : `provider:${JSON.stringify([record.provider, record.source_display || ''])}`;
export const routingClientId = (record: Pick<UsageRecord, 'client_agent'>) => `client:${usageClientAgent(record).id}`;
export const routingAgentId = (record: Pick<UsageRecord, 'client_agent'>) => `agent:${usageClientAgent(record).id}`;
export const routingDestinationId = (record: UsageRecord) => `route:${JSON.stringify([routingAgentId(record), routingModelId(record), record.provider || '', routingTargetId(record)])}`;
export const routingFinishedAt = (record: UsageRecord) => Date.parse(record.timestamp) + Math.max(0, record.latency_ms || 0);
export const edgeIdOf = (from: string, to: string) => JSON.stringify([from, to]);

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
      agentId, model: record.alias?.trim() || record.model?.trim() || '—', routeProvider: record.provider || '', credentialId,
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

export type RoutingStage = 'client' | 'model' | 'target';

export interface RoutingFlowAttempt {
  record: UsageRecord;
  targetId: string;
  latencyMs: number;
  failed: boolean;
}

export interface RoutingFlowRoute {
  key: string;
  requestId?: string;
  clientId: string;
  modelId: string;
  attempts: RoutingFlowAttempt[];
  finishedAtMs: number;
  isFailed: boolean;
  isRerouted: boolean;
}

export interface RoutingTopologyNode {
  id: string;
  stage: RoutingStage;
  name: string;
  meta: string;
  iconHint: string;
  clientId?: ClientAgent['id'];
  sortKey: string;
  /** Requests (client, model) or attempts (credential) in the rolling window. */
  count: number;
  failures: number;
  latencyMs: number;
  lastAtMs: number;
  cooldown?: RoutingCooldown;
}

export interface RoutingTopologyEdge {
  id: string;
  from: string;
  to: string;
  count: number;
}

export interface RoutingTopology {
  clients: RoutingTopologyNode[];
  models: RoutingTopologyNode[];
  targets: RoutingTopologyNode[];
  edges: RoutingTopologyEdge[];
  routes: RoutingFlowRoute[];
  requests: number;
  attempts: number;
  failures: number;
  hidden: Record<RoutingStage, number>;
}

export type RoutingCooldownCause = 'quota' | 'rate_limit' | 'resting';

export interface ActiveRoutingCooldown {
  remainingSeconds: number;
  untilAtMs: number;
  cause: RoutingCooldownCause;
}

export function routingActiveCooldown(
  cooldown: RoutingCooldown,
  now: number,
): ActiveRoutingCooldown | null {
  let bestSeconds = 0;
  let bestCause: RoutingCooldownCause = 'resting';
  for (const record of cooldown.snapshot.records ?? []) {
    const remaining = cooldownRemainingSeconds(record, cooldown.snapshot.receivedAtMs, now);
    if (remaining > bestSeconds) {
      bestSeconds = remaining;
      bestCause =
        record.reason === 'quota' || record.reason === 'credential_quota'
          ? 'quota'
          : record.reason === 'rate_limit' || record.httpStatus === 429
            ? 'rate_limit'
            : 'resting';
    }
  }
  if (bestSeconds <= 0) return null;
  return {
    remainingSeconds: bestSeconds,
    untilAtMs: now + bestSeconds * 1000,
    cause: bestCause,
  };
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
      clientId: routingClientId(items[0]),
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

/**
 * Orders the three columns via unweighted barycentre sweeps so links cross as
 * little as possible without reshuffling when traffic volume changes.
 */
function orderColumns(
  columns: RoutingTopologyNode[][],
  edges: readonly RoutingTopologyEdge[],
): RoutingTopologyNode[][] {
  const neighbours = new Map<string, string[]>();
  for (const edge of edges) {
    let fromList = neighbours.get(edge.from);
    if (!fromList) {
      fromList = [];
      neighbours.set(edge.from, fromList);
    }
    fromList.push(edge.to);
    let toList = neighbours.get(edge.to);
    if (!toList) {
      toList = [];
      neighbours.set(edge.to, toList);
    }
    toList.push(edge.from);
  }
  const ordered = columns.map((column) =>
    [...column].sort((left, right) => left.sortKey.localeCompare(right.sortKey)),
  );
  const sortBy = (column: RoutingTopologyNode[], reference: RoutingTopologyNode[]) => {
    const position = new Map(reference.map((node, index) => [node.id, index]));
    const current = new Map(column.map((node, index) => [node.id, index]));
    const centre = (node: RoutingTopologyNode) => {
      const linked = (neighbours.get(node.id) ?? []).filter((id) => position.has(id));
      if (linked.length === 0) return current.get(node.id)!;
      return linked.reduce((sum, id) => sum + position.get(id)!, 0) / linked.length;
    };
    const centres = new Map(column.map((node) => [node.id, centre(node)]));
    column.sort(
      (left, right) =>
        centres.get(left.id)! - centres.get(right.id)! ||
        current.get(left.id)! - current.get(right.id)!,
    );
  };
  for (let sweep = 0; sweep < 2; sweep += 1) {
    for (let index = 1; index < ordered.length; index += 1) sortBy(ordered[index], ordered[index - 1]);
    for (let index = ordered.length - 2; index >= 0; index -= 1) sortBy(ordered[index], ordered[index + 1]);
  }
  for (let index = 1; index < ordered.length; index += 1) sortBy(ordered[index], ordered[index - 1]);
  return ordered;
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

  interface Tally {
    node: RoutingTopologyNode;
    latencyTotal: number;
  }

  const clientMap = new Map<string, Tally>();
  const modelMap = new Map<string, Tally>();
  const targetMap = new Map<string, Tally>();
  const edgeMap = new Map<string, RoutingTopologyEdge>();

  const bumpEdge = (from: string, to: string) => {
    const id = edgeIdOf(from, to);
    const existing = edgeMap.get(id);
    if (existing) existing.count += 1;
    else edgeMap.set(id, { id, from, to, count: 1 });
  };

  for (const route of routes) {
    const first = route.attempts[0].record;
    const last = route.attempts[route.attempts.length - 1].record;
    const routeLatency = Math.max(0, last.latency_ms || 0);

    // Client node (counted per logical request)
    const client = usageClientAgent(first);
    const existingClient = clientMap.get(route.clientId);
    if (!existingClient) {
      clientMap.set(route.clientId, {
        node: {
          id: route.clientId,
          stage: 'client',
          name: client.name || '',
          meta: '',
          iconHint: client.icon || '',
          clientId: client.id,
          sortKey: client.id,
          count: 1,
          failures: route.isFailed ? 1 : 0,
          latencyMs: Math.round(routeLatency),
          lastAtMs: route.finishedAtMs,
        },
        latencyTotal: routeLatency,
      });
    } else {
      const { node } = existingClient;
      node.count += 1;
      node.failures += route.isFailed ? 1 : 0;
      existingClient.latencyTotal += routeLatency;
      node.latencyMs = Math.round(existingClient.latencyTotal / node.count);
      node.lastAtMs = Math.max(node.lastAtMs, route.finishedAtMs);
    }

    // Model node (counted per logical request)
    const callModel = routingCallModel(last);
    const servedModel = last.model?.trim() || '';
    const modelMeta = servedModel && servedModel !== callModel ? servedModel : '';
    const existingModel = modelMap.get(route.modelId);
    if (!existingModel) {
      modelMap.set(route.modelId, {
        node: {
          id: route.modelId,
          stage: 'model',
          name: callModel,
          meta: modelMeta,
          iconHint: callModel || servedModel || last.provider || '',
          sortKey: callModel,
          count: 1,
          failures: route.isFailed ? 1 : 0,
          latencyMs: Math.round(routeLatency),
          lastAtMs: route.finishedAtMs,
        },
        latencyTotal: routeLatency,
      });
    } else {
      const { node } = existingModel;
      node.count += 1;
      node.failures += route.isFailed ? 1 : 0;
      existingModel.latencyTotal += routeLatency;
      node.latencyMs = Math.round(existingModel.latencyTotal / node.count);
      if (route.finishedAtMs >= node.lastAtMs) {
        node.lastAtMs = route.finishedAtMs;
        if (modelMeta) node.meta = modelMeta;
      }
    }

    bumpEdge(route.clientId, route.modelId);

    // Target credential nodes (counted per attempt)
    for (const attempt of route.attempts) {
      const record = attempt.record;
      const targetId = attempt.targetId;
      const finished = routingFinishedAt(record);
      const credential = inventory.get(targetId);
      const cooldown = cooling.get(targetId);
      const rawProvider = credential?.provider || record.provider || cooldown?.provider || '';
      const title =
        resolveRoutingProviderLabel(rawProvider, record.auth_type) ||
        credential?.name ||
        record.source_display ||
        '—';
      const credLabel = credential?.name || record.source_display || cooldown?.name || '';
      const targetMeta = credLabel && credLabel !== title ? credLabel : '';
      const existingTarget = targetMap.get(targetId);
      if (!existingTarget) {
        targetMap.set(targetId, {
          node: {
            id: targetId,
            stage: 'target',
            name: title,
            meta: targetMeta,
            iconHint: rawProvider || title,
            sortKey: `${rawProvider}\u0000${targetId}`,
            count: 1,
            failures: attempt.failed ? 1 : 0,
            latencyMs: Math.round(attempt.latencyMs),
            lastAtMs: finished,
            cooldown,
          },
          latencyTotal: attempt.latencyMs,
        });
      } else {
        const { node } = existingTarget;
        node.count += 1;
        node.failures += attempt.failed ? 1 : 0;
        existingTarget.latencyTotal += attempt.latencyMs;
        node.latencyMs = Math.round(existingTarget.latencyTotal / node.count);
        if (finished >= node.lastAtMs) {
          node.lastAtMs = finished;
          node.name = title;
          if (targetMeta) node.meta = targetMeta;
        }
        node.cooldown = cooldown;
      }

      bumpEdge(route.modelId, targetId);
    }
  }

  const byVolume = (left: RoutingTopologyNode, right: RoutingTopologyNode) =>
    right.count - left.count || right.lastAtMs - left.lastAtMs;
  const pickDrawn = (
    map: Map<string, Tally>,
    isPinned: (node: RoutingTopologyNode) => boolean = () => false,
  ) => {
    const all = [...map.values()].map((entry) => entry.node).sort(byVolume);
    return [...all.filter(isPinned), ...all.filter((node) => !isPinned(node))].slice(0, MAX_DRAWN_PER_STAGE);
  };

  const drawnClients = pickDrawn(clientMap);
  const drawnModels = pickDrawn(modelMap);
  const drawnTargets = pickDrawn(targetMap, (node) => Boolean(node.cooldown));

  const isDrawn = new Set([...drawnClients, ...drawnModels, ...drawnTargets].map((node) => node.id));
  const edges: RoutingTopologyEdge[] = [];
  for (const edge of edgeMap.values()) {
    if (isDrawn.has(edge.from) && isDrawn.has(edge.to)) edges.push(edge);
  }
  const [orderedClients, orderedModels, orderedTargets] = orderColumns(
    [drawnClients, drawnModels, drawnTargets],
    edges,
  );

  return {
    clients: orderedClients,
    models: orderedModels,
    targets: orderedTargets,
    edges,
    routes,
    requests: routes.length,
    attempts: recent.filter((record) => !record.canceled).length,
    failures: routes.filter((route) => route.isFailed).length,
    hidden: {
      client: Math.max(0, clientMap.size - drawnClients.length),
      model: Math.max(0, modelMap.size - drawnModels.length),
      target: Math.max(0, targetMap.size - drawnTargets.length),
    },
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
