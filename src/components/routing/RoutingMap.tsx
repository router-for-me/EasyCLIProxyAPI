import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type ReactNode,
  type RefObject,
} from 'react';
import { Monitor } from 'lucide-react';
import { BrandIcon } from '../BrandIcon';
import { Tooltip } from '../Tooltip';
import { useI18n } from '../../i18n';
import { usePrivacyMask } from '../../privacy';
import {
  edgeIdOf,
  groupRoutingRoutes,
  routingActiveCooldown,
  routingRecordId,
  topologyFromLiveView,
  type buildLiveRouting,
  type RoutingTopology,
  type RoutingTopologyEdge,
  type RoutingTopologyNode,
} from '../../services/usageRouting';
import type { UsageRecord } from '../../services/usage';
import type { RoutingDisplay, RoutingGroup } from '../../services/usageRoutingView';
import { CooldownLabel, cooldownUntilText } from './CooldownLabel';
import {
  computeRoutingLayout,
  easingOf,
  laneBetween,
  routingMetrics,
  type RoutingLayout,
  type RoutingMetrics,
} from './routingLayout';
import {
  MOTION_ROUTE_ENTER,
  MOTION_ROUTE_EXIT,
  MOTION_ROUTE_PRESENCE,
  prefersReducedMotion,
  usePrefersReducedMotion,
} from './routingMotion';
import { createPacketPlayer, type PacketRoute } from './routingPackets';
import { usePresence, type PresencePhase } from './usePresence';

const useIsomorphicLayoutEffect = typeof window !== 'undefined' ? useLayoutEffect : useEffect;

const ENTER_RISE_PX = 4;
const LANE_DELAY_MS = Math.round(MOTION_ROUTE_ENTER.duration * 0.6);
const GLIDE_EASE = easingOf(MOTION_ROUTE_PRESENCE.easing);

/**
 * Models hold the fixed centre and never lift. Outer cards (clients and
 * credentials) breathe up 2px and settle back when a request docks, running as
 * an additive compositor `translate` so it composes with layout glides and
 * entrance motion without repainting lanes.
 */
const BREATH_LIFT_PX = 2;
const BREATH_RISE_MS = 160;
const BREATH_MS = 920;

const SSR_FALLBACK_WIDTH = 960;

const STAGES: ReadonlyArray<{
  stage: 'client' | 'model' | 'target';
  key: 'clients' | 'models' | 'targets';
  ariaKey: 'ui.liveRouting.clientsAria' | 'ui.liveRouting.modelsAria' | 'ui.liveRouting.targetsAria';
}> = [
  { stage: 'client', key: 'clients', ariaKey: 'ui.liveRouting.clientsAria' },
  { stage: 'model', key: 'models', ariaKey: 'ui.liveRouting.modelsAria' },
  { stage: 'target', key: 'targets', ariaKey: 'ui.liveRouting.targetsAria' },
];

const nodeKeyOf = (node: RoutingTopologyNode) => node.id;
const edgeKeyOf = (edge: RoutingTopologyEdge) => edge.id;

/** Elements registered by key, releasing detached callbacks on unmount. */
function useRegistry<T extends Element>() {
  return useMemo(() => {
    const elements = new Map<string, T>();
    const callbacks = new Map<string, (element: T | null) => void>();
    return {
      entries: () => elements.entries(),
      get: (key: string) => elements.get(key) ?? null,
      ref: (key: string) => {
        let callback = callbacks.get(key);
        if (!callback) {
          callback = (element: T | null) => {
            if (element) {
              elements.set(key, element);
              return;
            }
            elements.delete(key);
            callbacks.delete(key);
          };
          callbacks.set(key, callback);
        }
        return callback;
      },
    };
  }, []);
}

function restingOpacityOf(element: Element): number {
  if (typeof getComputedStyle !== 'function') return 1;
  const value = Number(getComputedStyle(element).opacity);
  return Number.isFinite(value) ? value : 1;
}

/**
 * Fades an element in on mount (drifting from `away`, after `delayMs`) and out
 * on exit, targeting its own computed resting opacity so neither end snaps.
 */
function usePresenceMotion(
  ref: RefObject<Element | null>,
  phase: PresencePhase,
  delayMs: number,
  away = 'none',
) {
  const isReducedMotion = usePrefersReducedMotion();
  const entranceRef = useRef<Animation | undefined>(undefined);

  useIsomorphicLayoutEffect(() => {
    const element = ref.current;
    if (!element || phase !== 'entering' || prefersReducedMotion() || typeof element.animate !== 'function') {
      return undefined;
    }
    const rest = restingOpacityOf(element);
    entranceRef.current = element.animate(
      [
        { opacity: 0, translate: away === 'none' ? '0' : away },
        { opacity: rest, translate: '0' },
      ],
      {
        duration: MOTION_ROUTE_ENTER.duration,
        easing: MOTION_ROUTE_ENTER.easing,
        delay: delayMs,
        fill: 'backwards',
      },
    );
    return () => entranceRef.current?.cancel();
    // Run entrance animation strictly once on initial mount.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useIsomorphicLayoutEffect(() => {
    if (isReducedMotion) entranceRef.current?.cancel();
  }, [isReducedMotion]);

  useIsomorphicLayoutEffect(() => {
    const element = ref.current;
    if (!element || phase !== 'exiting' || isReducedMotion || typeof element.animate !== 'function') {
      return undefined;
    }
    const animation = element.animate(
      [
        { opacity: restingOpacityOf(element), translate: '0' },
        { opacity: 0, translate: away === 'none' ? '0' : away },
      ],
      {
        duration: MOTION_ROUTE_EXIT.duration,
        easing: MOTION_ROUTE_EXIT.easing,
        fill: 'forwards',
      },
    );
    return () => animation.cancel();
  }, [phase, away, isReducedMotion, ref]);
}

export interface RoutingMapProps {
  view: ReturnType<typeof buildLiveRouting>;
  topology?: RoutingTopology;
  packets: UsageRecord[];
  now: number;
  paused?: boolean;
  display?: RoutingDisplay;
  onToggleGroup?: (group: RoutingGroup) => void;
  focusedRecord?: UsageRecord;
  onFocusRecord?: (record: UsageRecord) => void;
  error?: string;
}

export const RoutingMap = memo(function RoutingMap({
  view,
  topology: passedTopology,
  packets,
  now,
  paused = false,
}: RoutingMapProps) {
  const { t } = useI18n();
  const isServer = typeof window === 'undefined';
  const planeRef = useRef<HTMLDivElement>(null);
  const layerRef = useRef<SVGGElement>(null);

  const tiles = useRegistry<HTMLElement>();
  const lanes = useRegistry<SVGPathElement>();
  const washes = useRegistry<HTMLElement>();
  const halos = useRegistry<HTMLElement>();

  const isReducedMotion = usePrefersReducedMotion();
  const exitMs = isReducedMotion ? 0 : MOTION_ROUTE_EXIT.duration;

  const topology = useMemo(
    () => passedTopology ?? topologyFromLiveView(view, now),
    [passedTopology, view, now],
  );

  const clients = usePresence(topology.clients, nodeKeyOf, exitMs);
  const models = usePresence(topology.models, nodeKeyOf, exitMs);
  const targets = usePresence(topology.targets, nodeKeyOf, exitMs);
  const edges = usePresence(topology.edges, edgeKeyOf, exitMs);
  const columns = { clients, models, targets };

  const [width, setWidth] = useState(() => (isServer ? SSR_FALLBACK_WIDTH : 0));

  useIsomorphicLayoutEffect(() => {
    const plane = planeRef.current;
    if (!plane) return undefined;
    const measure = () => {
      const next = Math.round(plane.getBoundingClientRect().width || plane.clientWidth || 0);
      if (next > 0) setWidth(next);
    };
    measure();
    if (typeof ResizeObserver === 'undefined') return undefined;
    const observer = new ResizeObserver((entries) => {
      const next = Math.round(entries[0]?.contentRect.width ?? plane.clientWidth ?? 0);
      if (next > 0) setWidth(next);
    });
    observer.observe(plane);
    return () => observer.disconnect();
  }, []);

  const effectiveWidth = width > 0 ? width : isServer ? SSR_FALLBACK_WIDTH : 0;
  const metrics = useMemo(() => routingMetrics(effectiveWidth), [effectiveWidth]);

  // Lay out only present/entering nodes and edges; exiting nodes fade where they stood.
  const layout = useMemo<RoutingLayout>(() => {
    if (!(effectiveWidth > 0)) return new Map();
    const present = <T,>(entries: ReadonlyArray<{ key: string; item: T; phase: PresencePhase }>) =>
      entries.filter((entry) => entry.phase !== 'exiting');
    return computeRoutingLayout({
      width: effectiveWidth,
      columns: {
        client: present(clients).map((entry) => entry.key),
        model: present(models).map((entry) => entry.key),
        target: present(targets).map((entry) => entry.key),
      },
      links: present(edges).map((entry) => [entry.item.from, entry.item.to] as const),
    });
  }, [effectiveWidth, clients, models, targets, edges]);

  const laneEndsRef = useRef(new Map<string, readonly [string, string]>());
  laneEndsRef.current = new Map(edges.map((entry) => [entry.key, [entry.item.from, entry.item.to] as const]));

  const paint = useCallback(
    (positions: RoutingLayout, shape: RoutingMetrics) => {
      for (const [id, element] of tiles.entries()) {
        const point = positions.get(id);
        if (!point) continue;
        const transform = `translate3d(${point.x.toFixed(2)}px, ${point.y.toFixed(2)}px, 0)`;
        if (element.style.transform !== transform) element.style.transform = transform;
      }
      for (const [id, path] of lanes.entries()) {
        const ends = laneEndsRef.current.get(id);
        const from = ends && positions.get(ends[0]);
        const to = ends && positions.get(ends[1]);
        const d = from && to ? laneBetween(from, to, shape) : '';
        if (path.getAttribute('d') !== d) path.setAttribute('d', d);
      }
    },
    [tiles, lanes],
  );

  const targetRef = useRef<RoutingLayout>(new Map());
  const shownRef = useRef<RoutingLayout>(new Map());
  const glideRef = useRef<{ from: RoutingLayout; startedAt: number } | undefined>(undefined);
  const breathsRef = useRef(new Map<string, Animation>());
  const modelIdsRef = useRef(new Set<string>());
  modelIdsRef.current = new Set(topology.models.map((node) => node.id));
  const metricsRef = useRef(metrics);
  metricsRef.current = metrics;
  const frameRef = useRef(0);

  const leavingRef = useRef(new Set<string>());
  const hiddenRef = useRef(new Set<string>());

  const withLeaving = useCallback(
    (positions: RoutingLayout, shown: RoutingLayout): RoutingLayout => {
      for (const id of hiddenRef.current) {
        if (leavingRef.current.has(id)) continue;
        const element = tiles.get(id);
        if (element) element.style.visibility = '';
        hiddenRef.current.delete(id);
      }
      if (leavingRef.current.size === 0) return positions;
      const result = new Map(positions);
      const { cardWidth, cardHeight } = metricsRef.current;
      for (const id of leavingRef.current) {
        const point = shown.get(id);
        if (!point || result.has(id)) continue;
        const isCovered = [...positions].some(
          ([other, at]) =>
            other !== id && Math.abs(at.x - point.x) < cardWidth && Math.abs(at.y - point.y) < cardHeight,
        );
        const element = tiles.get(id);
        if (element) element.style.visibility = isCovered ? 'hidden' : '';
        if (isCovered) hiddenRef.current.add(id);
        else hiddenRef.current.delete(id);
        if (isCovered) continue;
        result.set(id, point);
      }
      return result;
    },
    [tiles],
  );

  const tick = useCallback(
    (ts: number) => {
      frameRef.current = 0;
      const target = targetRef.current;
      let base = target;
      const glide = glideRef.current;
      if (glide) {
        const progress = GLIDE_EASE(Math.min(1, (ts - glide.startedAt) / MOTION_ROUTE_PRESENCE.duration));
        base = new Map();
        for (const [id, point] of target) {
          const from = glide.from.get(id) ?? point;
          base.set(id, {
            x: from.x + (point.x - from.x) * progress,
            y: from.y + (point.y - from.y) * progress,
          });
        }
        if (progress >= 1) glideRef.current = undefined;
      }
      base = withLeaving(base, glide?.from ?? shownRef.current);
      shownRef.current = base;
      paint(base, metricsRef.current);
      if (glideRef.current) frameRef.current = requestAnimationFrame(tick);
    },
    [paint, withLeaving],
  );

  const kick = useCallback(() => {
    if (!frameRef.current) frameRef.current = requestAnimationFrame(tick);
  }, [tick]);

  const settleBreaths = useCallback(() => {
    for (const animation of breathsRef.current.values()) animation.cancel();
    breathsRef.current.clear();
  }, []);

  useEffect(
    () => () => {
      cancelAnimationFrame(frameRef.current);
      settleBreaths();
    },
    [settleBreaths],
  );

  const breathe = useCallback(
    (nodeId: string) => {
      const element = tiles.get(nodeId);
      if (
        prefersReducedMotion() ||
        !element ||
        typeof element.animate !== 'function' ||
        modelIdsRef.current.has(nodeId)
      ) {
        return;
      }
      const breaths = breathsRef.current;
      if (breaths.has(nodeId)) return;
      const animation = element.animate(
        [
          { translate: '0 0', easing: 'cubic-bezier(0, 0, 0.4, 1)' },
          {
            translate: `0 ${-BREATH_LIFT_PX}px`,
            offset: BREATH_RISE_MS / BREATH_MS,
            easing: MOTION_ROUTE_PRESENCE.easing,
          },
          { translate: '0 0' },
        ],
        { duration: BREATH_MS, composite: 'add' },
      );
      breaths.set(nodeId, animation);
      const settle = () => {
        if (breaths.get(nodeId) === animation) breaths.delete(nodeId);
      };
      animation.finished.then(settle, settle);
    },
    [tiles],
  );

  useIsomorphicLayoutEffect(() => {
    if (!(width > 0)) return;
    const from = shownRef.current;
    targetRef.current = layout;
    leavingRef.current = new Set(
      [...clients, ...models, ...targets]
        .filter((entry) => entry.phase === 'exiting')
        .map((entry) => entry.key),
    );
    const isMoving = [...layout].some(([id, point]) => {
      const was = from.get(id);
      return was !== undefined && (Math.abs(was.x - point.x) > 0.5 || Math.abs(was.y - point.y) > 0.5);
    });
    if (isMoving && !isReducedMotion && !paused) {
      glideRef.current = { from, startedAt: performance.now() };
      paint(
        withLeaving(new Map([...layout].map(([id, point]) => [id, from.get(id) ?? point])), from),
        metrics,
      );
      kick();
    } else {
      glideRef.current = undefined;
      shownRef.current = withLeaving(layout, from);
      paint(shownRef.current, metrics);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [layout, width, paint, kick, isReducedMotion, paused]);

  useEffect(() => {
    if (!paused && !isReducedMotion) return;
    cancelAnimationFrame(frameRef.current);
    frameRef.current = 0;
    glideRef.current = undefined;
    settleBreaths();
    shownRef.current = targetRef.current;
    if (targetRef.current.size > 0) paint(targetRef.current, metricsRef.current);
  }, [paused, isReducedMotion, paint, settleBreaths]);

  const playerRef = useRef<ReturnType<typeof createPacketPlayer> | undefined>(undefined);
  useEffect(() => {
    if (paused) {
      playerRef.current?.dispose();
      playerRef.current = undefined;
      return undefined;
    }
    const player = createPacketPlayer({
      layer: () => layerRef.current,
      path: lanes.get,
      wash: washes.get,
      halo: halos.get,
      lane: (route) => edgeIdOf(route.clientId, route.modelId),
      edge: (route, targetId) => edgeIdOf(route.modelId, targetId),
      onArrive: breathe,
      classNames: {
        packet: 'live-routing-packet',
        packetHead: 'live-routing-packet-head',
        packetTail: 'live-routing-packet-tail',
        washRequest: 'live-routing-wash-request',
        washSuccess: 'live-routing-wash-success',
        washFailure: 'live-routing-wash-failure',
      },
    });
    playerRef.current = player;
    return () => {
      player.dispose();
      playerRef.current = undefined;
    };
  }, [lanes, washes, halos, paused, breathe]);

  const lastBatchKeyRef = useRef('');
  useEffect(() => {
    if (paused || !packets.length || !(width > 0)) return;
    const batchKey = packets.map(routingRecordId).join('|');
    if (!batchKey || batchKey === lastBatchKeyRef.current) return;
    lastBatchKeyRef.current = batchKey;

    const routes: PacketRoute[] = groupRoutingRoutes(packets)
      .slice()
      .reverse()
      .map((route) => ({
        clientId: route.clientId,
        modelId: route.modelId,
        attempts: route.attempts.map((attempt) => ({
          targetId: attempt.targetId,
          latencyMs: attempt.latencyMs,
          failed: attempt.failed,
        })),
      }));

    if (routes.length > 0) {
      playerRef.current?.play(routes);
    }
  }, [packets, paused, width]);

  return (
    <div className="live-routing-wire live-routing-map" data-testid="routing-map" data-routing-map="">
      <div
        ref={planeRef}
        className={`live-routing-plane${metrics.isCompact ? ' live-routing-plane-compact' : ''}`}
        style={
          {
            height: metrics.planeHeight,
            '--tile-size': `${metrics.tile}px`,
            '--card-width': `${metrics.cardWidth}px`,
            '--card-height': `${metrics.cardHeight}px`,
          } as CSSProperties
        }
      >
        <svg className="live-routing-lanes" aria-hidden="true">
          {edges.map(({ key, item, phase }) => {
            let initialD: string | undefined;
            if (isServer) {
              const from = layout.get(item.from);
              const to = layout.get(item.to);
              if (from && to) initialD = laneBetween(from, to, metrics);
            }
            return (
              <Lane
                key={key}
                phase={phase}
                fromId={item.from}
                toId={item.to}
                initialD={initialD}
                pathRef={lanes.ref(key)}
              />
            );
          })}
          <g ref={layerRef} data-testid="routing-packets" />
        </svg>

        {effectiveWidth > 0
          ? STAGES.map(({ stage, key, ariaKey }) => (
              <div
                key={stage}
                role="list"
                aria-label={t(ariaKey, { count: topology[key].length + topology.hidden[stage] })}
              >
                {columns[key].map(({ key: id, item, phase }) => {
                  const ssrPoint = isServer ? layout.get(id) : undefined;
                  const initialTransform = ssrPoint
                    ? `translate3d(${ssrPoint.x}px, ${ssrPoint.y}px, 0)`
                    : undefined;
                  return (
                    <TopologyNode
                      key={id}
                      node={item}
                      phase={phase}
                      isCompact={metrics.isCompact}
                      now={now}
                      initialTransform={initialTransform}
                      tileRef={tiles.ref(id)}
                      washRef={washes.ref(id)}
                      haloRef={halos.ref(id)}
                    />
                  );
                })}
              </div>
            ))
          : null}
      </div>
    </div>
  );
});

function Lane({
  phase,
  fromId,
  toId,
  initialD,
  pathRef,
}: {
  phase: PresencePhase;
  fromId: string;
  toId: string;
  initialD?: string;
  pathRef: (element: SVGPathElement | null) => void;
}) {
  const ref = useRef<SVGPathElement | null>(null);
  const setRef = useCallback(
    (element: SVGPathElement | null) => {
      ref.current = element;
      pathRef(element);
    },
    [pathRef],
  );
  usePresenceMotion(ref, phase, LANE_DELAY_MS);
  return (
    <path
      ref={setRef}
      d={initialD}
      className="live-routing-edge"
      data-testid="routing-lane"
      data-from={fromId}
      data-to={toId}
      data-phase={phase}
    />
  );
}

function nodeMark(node: RoutingTopologyNode): ReactNode {
  if (node.stage === 'client') {
    if (!node.iconHint || node.clientId === 'unknown' || node.clientId === 'other') {
      return <Monitor size={18} aria-hidden="true" />;
    }
    return <BrandIcon name={node.iconHint} size={18} />;
  }
  return <BrandIcon name={node.iconHint || node.name} size={20} />;
}

const TopologyNode = memo(function TopologyNode({
  node,
  phase,
  isCompact,
  now,
  initialTransform,
  tileRef,
  washRef,
  haloRef,
}: {
  node: RoutingTopologyNode;
  phase: PresencePhase;
  isCompact: boolean;
  now: number;
  initialTransform?: string;
  tileRef: (element: HTMLElement | null) => void;
  washRef: (element: HTMLElement | null) => void;
  haloRef: (element: HTMLElement | null) => void;
}) {
  const { t, formatNumber } = useI18n();
  const privacy = usePrivacyMask();
  const ref = useRef<HTMLDivElement | null>(null);
  usePresenceMotion(ref, phase, 0, `0 ${ENTER_RISE_PX}px`);

  const setRef = useCallback(
    (element: HTMLDivElement | null) => {
      ref.current = element;
      tileRef(element);
    },
    [tileRef],
  );

  const rawName =
    node.stage === 'client'
      ? node.clientId === 'unknown'
        ? t('routing.unknownClient')
        : node.clientId === 'other'
          ? t('routing.otherClient')
          : node.name || t('routing.unknownClient')
      : node.name;
  const shownName = node.stage === 'client' ? rawName : privacy.text(rawName);
  const shownMeta = node.meta ? privacy.text(node.meta) : '';
  const rate = t('ui.liveRouting.rate', { count: formatNumber(node.count) });

  const activeCooldown =
    node.stage === 'target' && node.cooldown ? routingActiveCooldown(node.cooldown, now) : null;
  const isResting = Boolean(activeCooldown);
  const isRefusing = node.stage === 'target' && node.failures > 0 && !isResting;

  const untilText =
    isCompact && isResting && node.cooldown ? cooldownUntilText(t, node.cooldown, now) : '';
  const failText = isRefusing ? t('ui.liveRouting.failedShort', { count: formatNumber(node.failures) }) : '';

  const compactTooltipMeta = isCompact ? (
    <span className="live-routing-tip-rows">
      <span>{shownMeta || rate}</span>
      {untilText ? <span className="live-routing-tip-warn">{untilText}</span> : null}
      {failText ? <span className="live-routing-tip-danger">{failText}</span> : null}
    </span>
  ) : undefined;

  const card = (
    <div
      ref={setRef}
      role="listitem"
      className={`live-routing-node${isResting ? ' live-routing-node-resting' : ''}`}
      data-testid={`routing-${node.stage}`}
      data-node={node.id}
      data-phase={phase}
      tabIndex={isCompact ? 0 : undefined}
      style={initialTransform ? { transform: initialTransform } : undefined}
    >
      <span ref={haloRef} className="live-routing-halo live-routing-card-halo" aria-hidden="true" />
      <span ref={washRef} className="live-routing-wash live-routing-card-wash" aria-hidden="true" />
      <span className="live-routing-tile live-routing-mark-well" aria-hidden="true">
        {nodeMark(node)}
      </span>
      {isCompact && (isResting || isRefusing) ? (
        <span
          className={`live-routing-corner-mark ${
            isResting ? 'live-routing-corner-resting' : 'live-routing-corner-refusing'
          }`}
          aria-hidden="true"
        />
      ) : null}
      <span className="live-routing-row-text">
        <span className="live-routing-row-name" title={!isCompact ? shownName : undefined}>
          {shownName}
        </span>
        <span className="live-routing-row-meta">
          <span title={!isCompact && shownMeta ? shownMeta : undefined}>{shownMeta || rate}</span>
          {isResting && node.cooldown ? <CooldownLabel cooldown={node.cooldown} nowMs={now} /> : null}
          {isRefusing ? <span className="live-routing-row-failures">{failText}</span> : null}
        </span>
      </span>
    </div>
  );

  if (!isCompact) return card;
  return (
    <Tooltip content={shownName} meta={compactTooltipMeta} placement="top" delay={120}>
      {card}
    </Tooltip>
  );
});
