import {
  MOTION_ROUTE,
  MOTION_ROUTE_GLOW,
  MOTION_ROUTE_LAND,
  prefersReducedMotion,
} from './routingMotion';

/**
 * The routing map's travelling requests: a short stroke of light leaves the
 * client, reaches the model it named, travels on to the credential CPA picked,
 * waits there while that credential answers, and returns the way it went.
 * A refused attempt returns to the model and sets out again for the next
 * credential CPA tried. Every request sets out in the map's neutral accent light,
 * and returns with its verdict colour (green or red). Verdict washes belong to
 * the credential alone: the model and client it returns through only catch the
 * neutral arrival light.
 *
 * Performance invariants:
 * - Glow interpolation tracks the active WAAPI Animation directly rather than
 *   calling `getComputedStyle` or `getAnimations()` (avoiding style flushes).
 * - Cubic Bezier lane lengths are evaluated analytically via 5-point
 *   Gauss-Legendre quadrature (`cubicLengthOf`) and cached per `d` string,
 *   avoiding expensive `SVGPathElement.getTotalLength()` calls during frames.
 */

export const MAX_REPLAYED_ROUTES = 8;
export const MAX_LIVE_PACKETS = 16;

const ROUTE_STAGGER_MS = 70;
const LANE_HOP_MS = Math.round(MOTION_ROUTE.duration * 0.85);
const EDGE_HOP_MS = MOTION_ROUTE.duration;
const REFUSAL_HOP_MS = Math.round(MOTION_ROUTE.duration * 0.75);
const REFUSAL_PAUSE_MS = 180;
const HEAD_PX = 18;
const TAIL_PX = 56;
const STROKE_PX = [HEAD_PX, TAIL_PX] as const;
const SVG_NS = 'http://www.w3.org/2000/svg';

const REQUEST_COLOR = 'var(--map-light)';
const VERDICT_COLORS: Record<Exclude<PacketTone, 'request'>, string> = {
  success: 'var(--color-success)',
  failure: 'var(--color-danger)',
};

export function holdFor(latencyMs: number): number {
  return Math.round(Math.min(480, Math.max(120, latencyMs / 20)));
}

export interface PacketRoute {
  clientId: string;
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
  lane: (route: PacketRoute) => string;
  edge: (route: PacketRoute, targetId: string) => string;
  onArrive?: (key: string) => void;
  classNames: {
    packet: string;
    packetHead: string;
    packetTail: string;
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
  resolve: (hasArrived: boolean) => void;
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
  animation?: Animation;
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
  const total = MOTION_ROUTE_GLOW.duration;
  if (!(elapsed > 0) || elapsed >= total) return 0;
  const riseEnd = total / 6;
  if (elapsed <= riseEnd) {
    return track.from + (track.peak - track.from) * (elapsed / riseEnd);
  }
  return track.peak * (1 - (elapsed - riseEnd) / (total - riseEnd));
}

const CUBIC_PATH =
  /^M\s*(-?[\d.]+)[\s,]+(-?[\d.]+)\s*C\s*(-?[\d.]+)[\s,]+(-?[\d.]+)[\s,]+(-?[\d.]+)[\s,]+(-?[\d.]+)[\s,]+(-?[\d.]+)[\s,]+(-?[\d.]+)\s*$/;
// Five-point Gauss-Legendre nodes and weights on [0, 1].
const GAUSS_T = [0.046910077, 0.2307653449, 0.5, 0.7692346551, 0.953089923];
const GAUSS_W = [0.1184634425, 0.2393143352, 0.2844444444, 0.2393143352, 0.1184634425];

/**
 * Evaluates the arc length of a single cubic Bezier path ("M x y C x1 y1 x2 y2 x y")
 * via 5-point Gauss-Legendre quadrature; returns undefined for non-cubic paths.
 */
export function cubicLengthOf(d: string): number | undefined {
  const match = CUBIC_PATH.exec(d);
  if (!match) return undefined;
  const [x0, y0, x1, y1, x2, y2, x3, y3] = match.slice(1).map(Number);
  let length = 0;
  for (let index = 0; index < GAUSS_T.length; index += 1) {
    const t = GAUSS_T[index];
    const u = 1 - t;
    const dx = 3 * u * u * (x1 - x0) + 6 * u * t * (x2 - x1) + 3 * t * t * (x3 - x2);
    const dy = 3 * u * u * (y1 - y0) + 6 * u * t * (y2 - y1) + 3 * t * t * (y3 - y2);
    length += GAUSS_W[index] * Math.hypot(dx, dy);
  }
  return length;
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

  const glow = (element: HTMLElement, peak: number) => {
    if (typeof element.animate !== 'function') return;
    const now = performance.now();
    const previous = glowTracks.get(element);
    const from = currentGlowOpacity(previous, now);
    const targetPeak = Math.max(from, peak);
    previous?.animation?.cancel();
    const animation = element.animate(
      [
        { opacity: from, easing: MOTION_ROUTE_LAND.easing },
        { opacity: targetPeak, offset: 1 / 6, easing: MOTION_ROUTE_GLOW.easing },
        { opacity: 0 },
      ],
      { duration: MOTION_ROUTE_GLOW.duration },
    );
    glowTracks.set(element, { startedAt: now, from, peak: targetPeak, animation });
    void track(animation);
  };

  const acknowledge = (key: string, tone: PacketTone, isWashed = true) => {
    stage.onArrive?.(key);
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
    if (!d) return null;
    const cached = pathGeometry.get(path);
    if (cached && cached.d === d) return cached;
    const length = cubicLengthOf(d) ?? (typeof path.getTotalLength === 'function' ? path.getTotalLength() : 0);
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
    const origin = route.clientId;
    const hub = route.modelId;
    try {
      const home = stage.lane(route);
      acknowledge(origin, 'request');
      if (!(await fly(trip, packet, home, REQUEST_COLOR, false, LANE_HOP_MS))) return;
      acknowledge(hub, 'request');

      for (let index = 0; index < route.attempts.length; index += 1) {
        const attempt = route.attempts[index];
        const edge = stage.edge(route, attempt.targetId);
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
            acknowledge(hub, 'request');
            continue;
          }
        } else {
          acknowledge(attempt.targetId, 'success');
        }
        const tone = attempt.failed ? 'failure' : 'success';
        if (!(await fly(trip, packet, edge, VERDICT_COLORS[tone], true, EDGE_HOP_MS))) return;
        acknowledge(hub, 'request');
        if (!(await fly(trip, packet, home, VERDICT_COLORS[tone], true, LANE_HOP_MS))) return;
        acknowledge(origin, 'request');
        break;
      }
    } finally {
      inFlight -= 1;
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
      const playable = routes.filter(
        (route) =>
          Boolean(stage.path(stage.lane(route))) &&
          route.attempts.every((attempt) => Boolean(stage.path(stage.edge(route, attempt.targetId)))),
      );
      playable.slice(-MAX_REPLAYED_ROUTES).forEach((route, index) => {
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
