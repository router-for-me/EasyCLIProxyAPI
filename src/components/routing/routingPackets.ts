import { prefersReducedMotion } from './rowMotion';

export const MAX_REPLAYED_ROUTES = 8;
export const MAX_LIVE_PACKETS = 16;

const ROUTE_STAGGER_MS = 70;
const BASE_HOP_MS = 380;
const LANE_HOP_MS = Math.round(BASE_HOP_MS * 0.85);
const EDGE_HOP_MS = BASE_HOP_MS;
const REFUSAL_HOP_MS = Math.round(BASE_HOP_MS * 0.75);
const REFUSAL_PAUSE_MS = 180;
const GLOW_DURATION_MS = 560;
const HEAD_PX = 18;
const TAIL_PX = 56;
const STROKE_PX = [HEAD_PX, TAIL_PX] as const;
const SVG_NS = 'http://www.w3.org/2000/svg';

const REQUEST_COLOR = 'var(--map-light)';
const VERDICT_COLORS = {
  success: 'var(--color-success)',
  failure: 'var(--color-danger)',
} as const;

export const GATEWAY_NODE = 'gateway';

export function laneKey(modelId: string): string {
  return `in:${modelId}`;
}

export function edgeKey(targetId: string): string {
  return `out:${targetId}`;
}

export function holdFor(latencyMs: number): number {
  return Math.round(Math.min(480, Math.max(120, latencyMs / 20)));
}

export interface PacketRoute {
  modelId: string;
  attempts: ReadonlyArray<{
    targetId: string;
    latencyMs: number;
    failed: boolean;
  }>;
}

export type PacketTone = 'request' | 'success' | 'failure';

export interface PacketStage {
  layer: () => SVGGElement | null;
  path: (key: string) => SVGPathElement | null;
  wash: (key: string) => HTMLElement | null;
  halo: (key: string) => HTMLElement | null;
  gateway: () => HTMLElement | null;
  classNames: {
    packet: string;
    packetHead: string;
    packetTail: string;
    gatewayBusy: string;
    washRequest: string;
    washSuccess: string;
    washFailure: string;
  };
}

interface Flight {
  packet: Packet;
  pathKey: string;
  isBack: boolean;
  startedAt: number;
  durationMs: number;
  resolve: (arrived: boolean) => void;
}

interface Packet {
  holder: SVGGElement;
  strokes: SVGPathElement[];
  appliedD: string;
  appliedDashKey: string;
}

interface GlowTrack {
  startedAt: number;
  from: number;
  peak: number;
}

interface PathGeometryCache {
  d: string;
  length: number;
  dashHead: string;
  dashTail: string;
}

function easeInOutQuad(progress: number): number {
  return progress < 0.5 ? 2 * progress ** 2 : 1 - (-2 * progress + 2) ** 2 / 2;
}

function currentGlowOpacity(track: GlowTrack | undefined, now: number): number {
  if (!track) return 0;
  const elapsed = now - track.startedAt;
  if (!(elapsed > 0) || elapsed >= GLOW_DURATION_MS) return 0;
  const riseEnd = GLOW_DURATION_MS / 6;
  if (elapsed <= riseEnd) {
    return track.from + (track.peak - track.from) * (elapsed / riseEnd);
  }
  return track.peak * (1 - (elapsed - riseEnd) / (GLOW_DURATION_MS - riseEnd));
}

export function createPacketPlayer(stage: PacketStage) {
  const flights = new Set<Flight>();
  const animations = new Set<Animation>();
  const timers = new Set<ReturnType<typeof setTimeout>>();
  const waits = new Map<ReturnType<typeof setTimeout>, () => void>();
  const packets = new Set<Packet>();
  const glowTracks = new WeakMap<HTMLElement, GlowTrack>();
  const pathGeometry = new WeakMap<SVGPathElement, PathGeometryCache>();

  let frame = 0;
  let inFlight = 0;
  let isDisposed = false;
  let generation = 0;
  const isCurrent = (trip: number) => !isDisposed && trip === generation;

  const track = (animation: Animation): Promise<void> => {
    animations.add(animation);
    return animation.finished.then(
      () => {
        animations.delete(animation);
      },
      () => {
        animations.delete(animation);
      },
    );
  };

  const wait = (ms: number) =>
    new Promise<void>((resolve) => {
      const timer = setTimeout(() => {
        waits.delete(timer);
        resolve();
      }, ms);
      waits.set(timer, resolve);
    });

  const setBusy = () => {
    stage.gateway()?.classList.toggle(stage.classNames.gatewayBusy, inFlight > 0 && !isDisposed);
  };

  const glow = (element: HTMLElement, peak: number) => {
    if (typeof element.animate !== 'function') return;
    const now = performance.now();
    const from = currentGlowOpacity(glowTracks.get(element), now);
    const targetPeak = Math.max(from, peak);
    glowTracks.set(element, { startedAt: now, from, peak: targetPeak });
    for (const running of element.getAnimations()) running.cancel();
    void track(
      element.animate(
        [
          { opacity: from, easing: 'cubic-bezier(0.16, 1, 0.3, 1)' },
          { opacity: targetPeak, offset: 1 / 6, easing: 'cubic-bezier(0.33, 1, 0.68, 1)' },
          { opacity: 0 },
        ],
        { duration: GLOW_DURATION_MS },
      ),
    );
  };

  const acknowledge = (key: string, tone: PacketTone, isWashed = true) => {
    const halo = stage.halo(key);
    if (halo) glow(halo, 0.85);
    const wash = stage.wash(key);
    if (wash && isWashed) {
      const { washRequest, washSuccess, washFailure } = stage.classNames;
      wash.classList.remove(washRequest, washSuccess, washFailure);
      wash.classList.add(tone === 'success' ? washSuccess : tone === 'failure' ? washFailure : washRequest);
      wash.dataset.tone = tone;
      glow(wash, 1);
    }
  };

  const measurePath = (path: SVGPathElement): PathGeometryCache | null => {
    const d = path.getAttribute('d') ?? '';
    if (!d || typeof path.getTotalLength !== 'function') return null;
    const cached = pathGeometry.get(path);
    if (cached && cached.d === d) return cached;
    const length = path.getTotalLength();
    if (!(length > 0)) return null;
    const gap = (length + 2 * TAIL_PX).toFixed(1);
    const entry: PathGeometryCache = {
      d,
      length,
      dashHead: `${HEAD_PX} ${gap}`,
      dashTail: `${TAIL_PX} ${gap}`,
    };
    pathGeometry.set(path, entry);
    return entry;
  };

  const tick = (now: number) => {
    frame = 0;
    for (const flight of flights) {
      const path = stage.path(flight.pathKey);
      const geometry = path ? measurePath(path) : null;
      if (!geometry) {
        flights.delete(flight);
        flight.resolve(false);
        continue;
      }
      const { d, length, dashHead, dashTail } = geometry;
      const progress = Math.min(1, Math.max(0, (now - flight.startedAt) / flight.durationMs));
      const travelled = easeInOutQuad(progress) * (length + TAIL_PX);
      const packet = flight.packet;
      if (packet.appliedD !== d) {
        packet.strokes[0].setAttribute('d', d);
        packet.strokes[1].setAttribute('d', d);
        packet.appliedD = d;
      }
      if (packet.appliedDashKey !== dashHead) {
        packet.strokes[0].style.strokeDasharray = dashHead;
        packet.strokes[1].style.strokeDasharray = dashTail;
        packet.appliedDashKey = dashHead;
      }
      for (let index = 0; index < STROKE_PX.length; index += 1) {
        const dash = STROKE_PX[index];
        const offset = flight.isBack ? travelled - length : dash - travelled;
        packet.strokes[index].style.strokeDashoffset = offset.toFixed(1);
      }
      if (progress >= 1) {
        flights.delete(flight);
        flight.resolve(true);
      }
    }
    if (flights.size > 0 && !isDisposed) frame = requestAnimationFrame(tick);
  };

  const fly = (
    trip: number,
    packet: Packet,
    pathKey: string,
    color: string,
    isBack: boolean,
    durationMs: number,
  ): Promise<boolean> => {
    if (!isCurrent(trip) || !stage.path(pathKey)) return Promise.resolve(false);
    packet.holder.style.setProperty('--packet-color', color);
    return new Promise<boolean>((resolve) => {
      flights.add({ packet, pathKey, isBack, startedAt: performance.now(), durationMs, resolve });
      if (!frame) frame = requestAnimationFrame(tick);
    });
  };

  const launch = (): Packet | undefined => {
    const layer = stage.layer();
    if (!layer) return undefined;
    const holder = document.createElementNS(SVG_NS, 'g');
    holder.setAttribute('class', stage.classNames.packet);
    const strokes = [stage.classNames.packetHead, stage.classNames.packetTail].map((className) => {
      const stroke = document.createElementNS(SVG_NS, 'path');
      stroke.setAttribute('class', className);
      return stroke;
    });
    holder.append(strokes[1], strokes[0]);
    layer.appendChild(holder);
    const packet: Packet = { holder, strokes, appliedD: '', appliedDashKey: '' };
    packets.add(packet);
    return packet;
  };

  const land = (packet: Packet) => {
    packet.holder.remove();
    packets.delete(packet);
  };

  const replay = async (route: PacketRoute) => {
    const trip = generation;
    const packet = launch();
    if (!packet) return;
    inFlight += 1;
    setBusy();
    try {
      const home = laneKey(route.modelId);
      acknowledge(route.modelId, 'request');
      if (!(await fly(trip, packet, home, REQUEST_COLOR, false, LANE_HOP_MS))) return;
      acknowledge(GATEWAY_NODE, 'request');

      for (let index = 0; index < route.attempts.length; index += 1) {
        const attempt = route.attempts[index];
        const edge = edgeKey(attempt.targetId);
        if (!(await fly(trip, packet, edge, REQUEST_COLOR, false, EDGE_HOP_MS))) return;
        acknowledge(attempt.targetId, 'request', false);
        await wait(holdFor(attempt.latencyMs));
        if (!isCurrent(trip)) return;
        const isLast = index === route.attempts.length - 1;
        if (attempt.failed) {
          acknowledge(attempt.targetId, 'failure');
          await wait(REFUSAL_PAUSE_MS);
          if (!isCurrent(trip)) return;
          if (!isLast) {
            if (!(await fly(trip, packet, edge, VERDICT_COLORS.failure, true, REFUSAL_HOP_MS))) return;
            acknowledge(GATEWAY_NODE, 'failure');
            continue;
          }
        } else {
          acknowledge(attempt.targetId, 'success');
        }
        const tone = attempt.failed ? 'failure' : 'success';
        if (!(await fly(trip, packet, edge, VERDICT_COLORS[tone], true, EDGE_HOP_MS))) return;
        acknowledge(GATEWAY_NODE, tone);
        if (!(await fly(trip, packet, home, VERDICT_COLORS[tone], true, LANE_HOP_MS))) return;
        acknowledge(route.modelId, tone);
        break;
      }
    } finally {
      inFlight -= 1;
      setBusy();
      land(packet);
    }
  };

  const halt = () => {
    generation += 1;
    if (frame) cancelAnimationFrame(frame);
    frame = 0;
    for (const flight of flights) flight.resolve(false);
    flights.clear();
    for (const timer of timers) clearTimeout(timer);
    timers.clear();
    for (const [timer, resolve] of waits) {
      clearTimeout(timer);
      resolve();
    }
    waits.clear();
    for (const animation of animations) animation.cancel();
    animations.clear();
    for (const packet of packets) packet.holder.remove();
    packets.clear();
    stage.gateway()?.classList.remove(stage.classNames.gatewayBusy);
  };

  const isPageHidden = () => typeof document !== 'undefined' && document.visibilityState === 'hidden';
  const onVisibilityChange = () => {
    if (isPageHidden()) halt();
  };
  if (typeof document !== 'undefined') {
    document.addEventListener('visibilitychange', onVisibilityChange);
  }
  const media =
    typeof window !== 'undefined' && typeof window.matchMedia === 'function'
      ? window.matchMedia('(prefers-reduced-motion: reduce)')
      : null;
  const onMotionChange = () => {
    if (prefersReducedMotion()) halt();
  };
  media?.addEventListener('change', onMotionChange);

  return {
    play(routes: readonly PacketRoute[]) {
      if (isDisposed || isPageHidden() || prefersReducedMotion()) return;
      routes.slice(-MAX_REPLAYED_ROUTES).forEach((route, index) => {
        const timer = setTimeout(() => {
          timers.delete(timer);
          if (isDisposed || isPageHidden() || prefersReducedMotion() || inFlight >= MAX_LIVE_PACKETS) return;
          void replay(route);
        }, index * ROUTE_STAGGER_MS);
        timers.add(timer);
      });
    },
    dispose() {
      isDisposed = true;
      media?.removeEventListener('change', onMotionChange);
      if (typeof document !== 'undefined') {
        document.removeEventListener('visibilitychange', onVisibilityChange);
      }
      halt();
    },
  };
}
