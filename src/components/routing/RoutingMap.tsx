import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type RefObject } from 'react';
import appLogo from '../../assets/logo.jpg';
import { Badge } from '../Badge';
import { BrandIcon } from '../BrandIcon';
import { useI18n } from '../../i18n';
import { usePrivacyMask } from '../../privacy';
import {
  formatRoutingCooldownShort,
  groupRoutingRoutes,
  routingCooldownSeconds,
  routingRecordId,
  topologyFromLiveView,
  type buildLiveRouting,
  type RoutingCooldown,
  type RoutingModelSummary,
  type RoutingTargetSummary,
} from '../../services/usageRouting';
import type { UsageRecord } from '../../services/usage';
import type { RoutingDisplay, RoutingGroup } from '../../services/usageRoutingView';
import { createPacketPlayer, edgeKey, GATEWAY_NODE, laneKey, type PacketRoute } from './routingPackets';
import { ROUTE_EXIT_MS, ROUTE_PRESENCE_MS, prefersReducedMotion, useFlip, useLaneMotion, usePrefersReducedMotion, useRowMotion } from './rowMotion';
import { usePresence, type PresencePhase } from './usePresence';

const useIsomorphicLayoutEffect = typeof window !== 'undefined' ? useLayoutEffect : useEffect;

interface Point {
  x: number;
  y: number;
}

const PRESENCE_SHIFT_PX = 12;
const COMPACT_SPINE_MAX_WIDTH = 620;
const DENSE_ROWS = 4;
const GHOST_ID = '\u0000ghost';
const ORBIT_BOX = 184;
const TRACKING_MS = ROUTE_PRESENCE_MS + 180;

function curve(from: Point, to: Point): string {
  const dx = (to.x - from.x) * 0.55;
  return `M ${from.x.toFixed(1)} ${from.y.toFixed(1)} C ${(from.x + dx).toFixed(1)} ${from.y.toFixed(1)}, ${(to.x - dx).toFixed(1)} ${to.y.toFixed(1)}, ${to.x.toFixed(1)} ${to.y.toFixed(1)}`;
}

function awayFrom(side: 1 | -1, container: HTMLElement | null): string {
  const panel = container?.closest<HTMLElement>('[data-testid="dashboard-routing"]') ?? container;
  const effectiveSide = side === 1 && panel && panel.clientWidth > 0 && panel.clientWidth <= COMPACT_SPINE_MAX_WIDTH ? -1 : side;
  return `translateX(${effectiveSide * PRESENCE_SHIFT_PX}px)`;
}

function formatLatency(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return '—';
  if (ms < 1000) return `${Math.round(ms)} ms`;
  return `${(ms / 1000).toFixed(ms < 10_000 ? 1 : 0)} s`;
}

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
            if (element) elements.set(key, element);
            else elements.delete(key);
          };
          callbacks.set(key, callback);
        }
        return callback;
      },
    };
  }, []);
}

const modelKeyOf = (row: RoutingModelSummary) => row.id;
const targetKeyOf = (target: RoutingTargetSummary) => target.id;
const ghostKeyOf = (key: string) => key;

export function RoutingMap({
  view,
  packets,
  now,
  paused = false,
  error,
}: {
  view: ReturnType<typeof buildLiveRouting>;
  packets: UsageRecord[];
  now: number;
  paused?: boolean;
  display?: RoutingDisplay;
  onToggleGroup?: (group: RoutingGroup) => void;
  focusedRecord?: UsageRecord;
  onFocusRecord?: (record: UsageRecord) => void;
  error?: string;
}) {
  const { t } = useI18n();
  const containerRef = useRef<HTMLDivElement>(null);
  const layerRef = useRef<SVGGElement>(null);
  const hubRef = useRef<HTMLDivElement>(null);
  const gatewayRef = useRef<HTMLSpanElement>(null);

  const paths = useRegistry<SVGPathElement>();
  const modelTiles = useRegistry<HTMLElement>();
  const targetTiles = useRegistry<HTMLElement>();
  const washes = useRegistry<HTMLElement>();
  const halos = useRegistry<HTMLElement>();

  const isReducedMotion = usePrefersReducedMotion();
  const exitMs = isReducedMotion ? 0 : ROUTE_EXIT_MS;

  const topology = useMemo(() => topologyFromLiveView(view, now), [view, now]);
  const isModelsEmpty = topology.models.length === 0;
  const isTargetsEmpty = topology.targets.length === 0;

  const models = usePresence(topology.models, modelKeyOf, exitMs);
  const targets = usePresence(topology.targets, targetKeyOf, exitMs);
  const modelGhostItems = useMemo(() => (isModelsEmpty ? [GHOST_ID] : []), [isModelsEmpty]);
  const targetGhostItems = useMemo(() => (isTargetsEmpty ? [GHOST_ID] : []), [isTargetsEmpty]);
  const modelGhosts = usePresence(modelGhostItems, ghostKeyOf, exitMs);
  const targetGhosts = usePresence(targetGhostItems, ghostKeyOf, exitMs);

  const draw = useCallback(() => {
    const container = containerRef.current;
    const gateway = gatewayRef.current;
    if (!container || !gateway) return;

    const box = container.getBoundingClientRect();
    if (!(box.width > 0 && box.height > 0)) return;
    const gwRect = gateway.getBoundingClientRect();
    const middleY = gwRect.top + gwRect.height / 2 - box.top;
    const gwLeftX = gwRect.left - box.left;
    const gwRightX = gwRect.right - box.left;
    const gwMidX = gwLeftX + gwRect.width / 2;

    const modelAnchors = new Map<string, Point>();
    for (const [id, element] of modelTiles.entries()) {
      const rect = element.getBoundingClientRect();
      modelAnchors.set(id, { x: rect.right - box.left, y: rect.top + rect.height / 2 - box.top });
    }

    let isSpineLayout = false;
    const targetAnchors = new Map<string, Point>();
    for (const [id, element] of targetTiles.entries()) {
      const rect = element.getBoundingClientRect();
      const targetMidX = rect.left - box.left + rect.width / 2;
      const isLeftOfGateway = targetMidX < gwMidX;
      if (isLeftOfGateway) isSpineLayout = true;
      targetAnchors.set(id, {
        x: (isLeftOfGateway ? rect.right : rect.left) - box.left,
        y: rect.top + rect.height / 2 - box.top,
      });
    }

    const portSpread = Math.min(10, gwRect.height * 0.16);
    const hubIn: Point = isSpineLayout ? { x: gwLeftX, y: middleY - portSpread } : { x: gwLeftX, y: middleY };
    const hubOut: Point = isSpineLayout ? { x: gwLeftX, y: middleY + portSpread } : { x: gwRightX, y: middleY };

    for (const [key, path] of paths.entries()) {
      let d = '';
      if (key.startsWith('in:')) {
        const from = modelAnchors.get(key.slice(3));
        if (from) d = curve(from, hubIn);
      } else if (key.startsWith('out:')) {
        const to = targetAnchors.get(key.slice(4));
        if (to) d = curve(hubOut, to);
      }
      if (path.getAttribute('d') !== d) path.setAttribute('d', d);
    }
  }, [modelTiles, targetTiles, paths]);

  const keysSignature = `${models.map((e) => e.key).join(',')}|${targets.map((e) => `${e.key}:${e.item.cooldown ? 1 : 0}`).join(',')}|${modelGhosts.length}:${targetGhosts.length}`;

  useIsomorphicLayoutEffect(() => {
    draw();
  }, [draw, keysSignature]);

  const trackingUntilRef = useRef(0);
  const trackingFrameRef = useRef(0);
  const settleFrameRef = useRef(0);

  const stopTracking = useCallback(() => {
    if (trackingFrameRef.current) {
      cancelAnimationFrame(trackingFrameRef.current);
      trackingFrameRef.current = 0;
    }
    if (settleFrameRef.current) {
      cancelAnimationFrame(settleFrameRef.current);
      settleFrameRef.current = 0;
    }
    trackingUntilRef.current = 0;
  }, []);

  const extendTracking = useCallback(
    (durationMs = TRACKING_MS) => {
      if (prefersReducedMotion()) return;
      trackingUntilRef.current = Math.max(trackingUntilRef.current, performance.now() + durationMs);
      if (trackingFrameRef.current) return;
      const step = (ts: number) => {
        draw();
        if (ts < trackingUntilRef.current && !prefersReducedMotion()) {
          trackingFrameRef.current = requestAnimationFrame(step);
        } else {
          trackingFrameRef.current = 0;
          trackingUntilRef.current = 0;
          settleFrameRef.current = requestAnimationFrame(() => {
            settleFrameRef.current = 0;
            draw();
          });
        }
      };
      trackingFrameRef.current = requestAnimationFrame(step);
    },
    [draw],
  );

  useEffect(() => () => stopTracking(), [stopTracking]);
  useIsomorphicLayoutEffect(() => {
    if (isReducedMotion) stopTracking();
  }, [isReducedMotion, stopTracking]);

  const notifyRowMotion = useCallback(() => {
    extendTracking(TRACKING_MS);
  }, [extendTracking]);

  const prevKeysRef = useRef(keysSignature);
  const hasTransientPhase =
    models.some((entry) => entry.phase !== 'present') ||
    targets.some((entry) => entry.phase !== 'present') ||
    modelGhosts.some((entry) => entry.phase !== 'present') ||
    targetGhosts.some((entry) => entry.phase !== 'present');

  useIsomorphicLayoutEffect(() => {
    const keysChanged = prevKeysRef.current !== keysSignature;
    prevKeysRef.current = keysSignature;
    if (!isReducedMotion && (hasTransientPhase || keysChanged)) {
      extendTracking(TRACKING_MS);
    }
  }, [keysSignature, hasTransientPhase, isReducedMotion, extendTracking]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container || typeof ResizeObserver === 'undefined') return undefined;
    const observer = new ResizeObserver(() => {
      draw();
    });
    observer.observe(container);
    return () => observer.disconnect();
  }, [draw]);

  const playerRef = useRef<ReturnType<typeof createPacketPlayer> | undefined>(undefined);
  useEffect(() => {
    if (paused) {
      playerRef.current?.dispose();
      playerRef.current = undefined;
      return undefined;
    }
    const player = createPacketPlayer({
      layer: () => layerRef.current,
      path: paths.get,
      wash: washes.get,
      halo: halos.get,
      gateway: () => hubRef.current,
      classNames: {
        packet: 'live-routing-packet',
        packetHead: 'live-routing-packet-head',
        packetTail: 'live-routing-packet-tail',
        gatewayBusy: 'live-routing-hub-busy',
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
  }, [paths, washes, halos, paused]);

  const lastBatchKeyRef = useRef('');
  useEffect(() => {
    if (paused || !packets.length) return;
    const batchKey = packets.map(routingRecordId).join('|');
    if (!batchKey || batchKey === lastBatchKeyRef.current) return;
    lastBatchKeyRef.current = batchKey;

    const routes: PacketRoute[] = groupRoutingRoutes(packets)
      .slice()
      .reverse()
      .map((route) => ({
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
  }, [packets, paused]);

  const isDense = Math.max(models.length, targets.length) > DENSE_ROWS;

  return (
    <div
      ref={containerRef}
      className={[
        'live-routing-wire',
        'live-routing-map',
        isDense ? 'live-routing-map-dense' : '',
        isModelsEmpty ? 'live-routing-map-idle' : '',
      ]
        .filter(Boolean)
        .join(' ')}
      data-testid="routing-map"
      data-routing-map=""
    >
      <svg className="live-routing-edges" aria-hidden="true">
        {modelGhosts.map(({ key, phase }) => (
          <GhostLane key={`ghost-in:${key}`} phase={phase} modelId={GHOST_ID} pathRef={paths.ref(laneKey(GHOST_ID))} />
        ))}
        {targetGhosts.map(({ key, phase }) => (
          <GhostLane key={`ghost-out:${key}`} phase={phase} targetId={GHOST_ID} pathRef={paths.ref(edgeKey(GHOST_ID))} />
        ))}
        {models.map(({ key, item, phase }) => (
          <Lane
            key={`in:${key}`}
            phase={phase}
            modelId={key}
            isFailing={item.requests > 0 && item.failures === item.requests}
            pathRef={paths.ref(laneKey(key))}
          />
        ))}
        {targets.map(({ key, item, phase }) => (
          <Lane
            key={`out:${key}`}
            phase={phase}
            targetId={key}
            isFailing={item.attempts > 0 && item.failures === item.attempts}
            isResting={Boolean(item.cooldown)}
            pathRef={paths.ref(edgeKey(key))}
          />
        ))}
        <g ref={layerRef} data-testid="routing-packets" />
      </svg>

      <div className="live-routing-column live-routing-column-models" role="list" aria-label={t('ui.liveRouting.modelsColumn')}>
        <ColumnHead label={t('ui.liveRouting.modelsColumn')} containerRef={containerRef} onMotion={notifyRowMotion} />
        {modelGhosts.map(({ key, phase }) => (
          <GhostNode
            key={key}
            side={-1}
            phase={phase}
            containerRef={containerRef}
            onMotion={notifyRowMotion}
            tileRef={modelTiles.ref(GHOST_ID)}
            title={error || t(paused ? 'routing.pausedEmpty' : 'routing.waiting')}
            hint={t('ui.liveRouting.emptyModelsHint')}
            testId="routing-empty"
          />
        ))}
        {models.map(({ key, item, phase }) => (
          <ModelNode
            key={key}
            row={item}
            phase={phase}
            containerRef={containerRef}
            onMotion={notifyRowMotion}
            tileRef={modelTiles.ref(key)}
            washRef={washes.ref(key)}
            haloRef={halos.ref(key)}
          />
        ))}
        {topology.hiddenModels > 0 ? (
          <div className="live-routing-column-more">{t('ui.liveRouting.moreModels', { count: topology.hiddenModels })}</div>
        ) : null}
      </div>

      <div className="live-routing-center">
        <div ref={hubRef} className="live-routing-hub" data-testid="routing-gateway" data-route-gateway="true">
          <svg className="live-routing-orbits" viewBox={`0 0 ${ORBIT_BOX} ${ORBIT_BOX}`} aria-hidden="true">
            <circle className="live-routing-orbit-outer" cx={ORBIT_BOX / 2} cy={ORBIT_BOX / 2} r={ORBIT_BOX / 2 - 1} />
            <circle className="live-routing-orbit-inner" cx={ORBIT_BOX / 2} cy={ORBIT_BOX / 2} r={ORBIT_BOX / 2 - 26} />
          </svg>
          <span className="live-routing-hub-glow" aria-hidden="true" />
          <span
            ref={gatewayRef}
            className="live-routing-tile live-routing-gateway"
            data-route-hub=""
            role="img"
            aria-label={t('ui.liveRouting.gatewayLabel')}
          >
            <TileLight washRef={washes.ref(GATEWAY_NODE)} haloRef={halos.ref(GATEWAY_NODE)} />
            <img src={appLogo} width={34} height={34} alt="" />
          </span>
        </div>
      </div>

      <div className="live-routing-column live-routing-column-targets" role="list" aria-label={t('ui.liveRouting.targetsColumn')}>
        <ColumnHead label={t('ui.liveRouting.targetsColumn')} containerRef={containerRef} onMotion={notifyRowMotion} />
        {targetGhosts.map(({ key, phase }) => (
          <GhostNode
            key={key}
            side={1}
            phase={phase}
            containerRef={containerRef}
            onMotion={notifyRowMotion}
            tileRef={targetTiles.ref(GHOST_ID)}
            title={t('ui.liveRouting.emptyTargetsTitle')}
            hint={t('ui.liveRouting.emptyTargetsHint')}
          />
        ))}
        {targets.map(({ key, item, phase }) => (
          <TargetNode
            key={key}
            target={item}
            phase={phase}
            now={now}
            containerRef={containerRef}
            onMotion={notifyRowMotion}
            tileRef={targetTiles.ref(key)}
            washRef={washes.ref(key)}
            haloRef={halos.ref(key)}
          />
        ))}
        {topology.hiddenTargets > 0 ? (
          <div className="live-routing-column-more">{t('ui.liveRouting.moreTargets', { count: topology.hiddenTargets })}</div>
        ) : null}
      </div>
    </div>
  );
}

function ColumnHead({
  label,
  containerRef,
  onMotion,
}: {
  label: string;
  containerRef: RefObject<HTMLElement | null>;
  onMotion: () => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  useFlip(ref, containerRef, onMotion);
  return (
    <div ref={ref} className="live-routing-column-head">
      {label}
    </div>
  );
}

function Lane({
  phase,
  modelId,
  targetId,
  isFailing,
  isResting = false,
  pathRef,
}: {
  phase: PresencePhase;
  modelId?: string;
  targetId?: string;
  isFailing: boolean;
  isResting?: boolean;
  pathRef: (element: SVGPathElement | null) => void;
}) {
  const groupRef = useRef<SVGGElement>(null);
  useLaneMotion(groupRef, phase);
  const classes = [
    'live-routing-edge',
    isFailing ? 'live-routing-edge-failing' : '',
    isResting ? 'live-routing-edge-resting' : '',
  ]
    .filter(Boolean)
    .join(' ');
  return (
    <g ref={groupRef} data-testid="routing-lane">
      <path ref={pathRef} data-model={modelId} data-target={targetId} className={classes} />
    </g>
  );
}

function GhostLane({
  phase,
  modelId,
  targetId,
  pathRef,
}: {
  phase: PresencePhase;
  modelId?: string;
  targetId?: string;
  pathRef: (element: SVGPathElement | null) => void;
}) {
  const groupRef = useRef<SVGGElement>(null);
  useLaneMotion(groupRef, phase);
  return (
    <g ref={groupRef}>
      <path ref={pathRef} data-model={modelId} data-target={targetId} className="live-routing-edge live-routing-edge-ghost" />
    </g>
  );
}

function GhostNode({
  side,
  phase,
  containerRef,
  onMotion,
  tileRef,
  title,
  hint,
  testId,
}: {
  side: 1 | -1;
  phase: PresencePhase;
  containerRef: RefObject<HTMLElement | null>;
  onMotion: () => void;
  tileRef: (element: HTMLElement | null) => void;
  title: string;
  hint: string;
  testId?: string;
}) {
  const ref = useRef<HTMLDivElement>(null);
  useRowMotion(ref, containerRef, { phase, away: awayFrom(side, containerRef.current), onMotion });
  const tile = (
    <span
      ref={tileRef}
      className="live-routing-tile live-routing-tile-ghost"
      data-route-model={side < 0 ? GHOST_ID : undefined}
      data-route-target={side > 0 ? GHOST_ID : undefined}
      aria-hidden="true"
    />
  );
  return (
    <div ref={ref} className="live-routing-node live-routing-node-ghost" data-testid={testId}>
      {side > 0 ? tile : null}
      <span className="live-routing-row-text">
        <span className="live-routing-row-name">{title}</span>
        <span className="live-routing-row-meta">{hint}</span>
      </span>
      {side < 0 ? tile : null}
    </div>
  );
}

function TileLight({
  washRef,
  haloRef,
}: {
  washRef: (element: HTMLElement | null) => void;
  haloRef: (element: HTMLElement | null) => void;
}) {
  return (
    <>
      <span ref={haloRef} className="live-routing-halo" aria-hidden="true" />
      <span ref={washRef} className="live-routing-wash" aria-hidden="true" />
    </>
  );
}

function ModelNode({
  row,
  phase,
  containerRef,
  onMotion,
  tileRef,
  washRef,
  haloRef,
}: {
  row: RoutingModelSummary;
  phase: PresencePhase;
  containerRef: RefObject<HTMLElement | null>;
  onMotion: () => void;
  tileRef: (element: HTMLElement | null) => void;
  washRef: (element: HTMLElement | null) => void;
  haloRef: (element: HTMLElement | null) => void;
}) {
  const { t, formatNumber } = useI18n();
  const privacy = usePrivacyMask();
  const ref = useRef<HTMLDivElement>(null);
  useRowMotion(ref, containerRef, { phase, away: awayFrom(-1, containerRef.current), onMotion });
  const shownName = privacy.text(row.name);

  return (
    <div ref={ref} role="listitem" className="live-routing-node" data-testid="routing-model" data-phase={phase}>
      <span className="live-routing-row-text">
        <span className="live-routing-row-name" title={shownName}>
          {shownName}
        </span>
        <span className="live-routing-row-meta">
          {t('ui.liveRouting.requestsCount', { count: formatNumber(row.requests) })}
          {row.latencyMs > 0 ? ` · ${formatLatency(row.latencyMs)}` : ''}
          {row.failures > 0 ? (
            <span className="live-routing-row-failures">
              {t('routing.failures', { count: formatNumber(row.failures) })}
            </span>
          ) : null}
        </span>
      </span>
      <span ref={tileRef} className="live-routing-tile" data-route-model={row.id}>
        <TileLight washRef={washRef} haloRef={haloRef} />
        <BrandIcon name={row.name || row.provider} size={20} />
      </span>
    </div>
  );
}

function CooldownBadge({ cooldown, now }: { cooldown: RoutingCooldown; now: number }) {
  const { t } = useI18n();
  const [tickNow, setTickNow] = useState(now);

  useEffect(() => {
    setTickNow(now);
  }, [now]);

  useEffect(() => {
    const remainingSec = routingCooldownSeconds(cooldown, tickNow);
    if (remainingSec <= 0) return undefined;
    const stepMs = remainingSec <= 120 ? 1000 : 15_000;
    const timer = setTimeout(() => {
      if (typeof document === 'undefined' || document.visibilityState === 'visible') {
        setTickNow(Date.now());
      }
    }, stepMs);
    return () => clearTimeout(timer);
  }, [cooldown, tickNow]);

  const seconds = routingCooldownSeconds(cooldown, tickNow);
  const formatted = formatRoutingCooldownShort(seconds);
  const unitKey =
    formatted.unit === 's'
      ? 'ui.liveRouting.unitS'
      : formatted.unit === 'min'
        ? 'ui.liveRouting.unitMin'
        : 'ui.liveRouting.unitH';

  return (
    <Badge tone="warning" size="sm">
      {t('ui.liveRouting.coolingShort', { value: formatted.value, unit: t(unitKey) })}
    </Badge>
  );
}

function TargetNode({
  target,
  phase,
  now,
  containerRef,
  onMotion,
  tileRef,
  washRef,
  haloRef,
}: {
  target: RoutingTargetSummary;
  phase: PresencePhase;
  now: number;
  containerRef: RefObject<HTMLElement | null>;
  onMotion: () => void;
  tileRef: (element: HTMLElement | null) => void;
  washRef: (element: HTMLElement | null) => void;
  haloRef: (element: HTMLElement | null) => void;
}) {
  const { t, formatNumber } = useI18n();
  const privacy = usePrivacyMask();
  const ref = useRef<HTMLDivElement>(null);
  useRowMotion(ref, containerRef, { phase, away: awayFrom(1, containerRef.current), onMotion });
  const shownTitle = privacy.text(target.title);
  const shownCred = privacy.text(target.credential);
  const metaParts = [
    shownCred,
    target.attempts > 0 ? `${formatNumber(target.attempts)} · ${formatLatency(target.latencyMs)}` : '',
  ].filter(Boolean);

  return (
    <div
      ref={ref}
      role="listitem"
      className={`live-routing-node${target.cooldown ? ' live-routing-node-resting' : ''}`}
      data-testid="routing-target"
      data-phase={phase}
    >
      <span ref={tileRef} className="live-routing-tile" data-route-target={target.id}>
        <TileLight washRef={washRef} haloRef={haloRef} />
        <BrandIcon name={target.iconHint} size={20} />
      </span>
      <span className="live-routing-row-text">
        <span className="live-routing-row-title">
          <span className="live-routing-row-name" title={shownTitle}>
            {shownTitle}
          </span>
          {target.cooldown ? <CooldownBadge cooldown={target.cooldown} now={now} /> : null}
        </span>
        <span className="live-routing-row-meta" title={shownCred || undefined}>
          {metaParts.join(' · ') || '—'}
          {target.failures > 0 && !target.cooldown ? (
            <span className="live-routing-row-failures">
              {t('routing.failures', { count: formatNumber(target.failures) })}
            </span>
          ) : null}
        </span>
      </span>
    </div>
  );
}
