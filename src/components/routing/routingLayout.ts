export type RoutingColumn = 'client' | 'model' | 'target';
export const MAX_ROUTING_ROWS = 4;
export const COMPACT_MAP_WIDTH = 480;

const [MAX_CARD_WIDTH, PAD_Y, CLIENT_FAN, TARGET_FAN, CLIENT_LEAN, TARGET_LEAN, MIN_BEND_ROWS, OUTER_SPAN_ROWS] = [
  248, 16, 0.85, 1.5, 0.35, 0.45, 0.3, 4,
];

export const planeInsetFor = (width: number): number => (width < COMPACT_MAP_WIDTH ? 8 : width < 760 ? 16 : 28);

export interface RoutingMetrics {
  isCompact: boolean; cardWidth: number; cardHeight: number; tile: number;
  pitch: number; planeHeight: number; columnX: Record<RoutingColumn, number>;
}
export interface RoutingLayoutInput { width: number; columns: Record<RoutingColumn, readonly string[]>; links: ReadonlyArray<readonly [string, string]> }
export type RoutingLayout = Map<string, { x: number; y: number }>;

export function routingMetrics(width: number): RoutingMetrics {
  const isCompact = width < COMPACT_MAP_WIDTH;
  const cardHeight = isCompact ? 40 : 48;
  const pitch = cardHeight + (isCompact ? 10 : 12);
  const inset = planeInsetFor(width);
  const usable = Math.max(0, width - 2 * inset);
  const cardWidth = isCompact ? cardHeight : Math.max(0, Math.min(MAX_CARD_WIDTH, (usable - 2 * (width < 760 ? 52 : 88)) / 3));
  const step = (usable - cardWidth) / 2;
  return {
    isCompact, cardWidth, cardHeight, tile: cardHeight - 8, pitch,
    planeHeight: Math.round(OUTER_SPAN_ROWS * pitch + cardHeight + 2 * PAD_Y),
    columnX: { client: inset, model: inset + Math.max(0, step), target: inset + Math.max(0, 2 * step) },
  };
}

/** Constrained least-squares column placement (Pool Adjacent Violators in gap-adjusted space). */
export function spreadColumn(desired: readonly number[], gap: number, low: number, high: number): number[] {
  const count = desired.length;
  if (!count) return [];
  if (count > 1 && (count - 1) * gap > high - low) return desired.map((_, i) => low + (i * (high - low)) / (count - 1));
  const top = high - (count - 1) * gap;
  const blocks: Array<{ sum: number; size: number }> = [];
  desired.forEach((v, i) => {
    blocks.push({ sum: v - i * gap, size: 1 });
    while (blocks.length > 1) {
      const [prev, last] = [blocks[blocks.length - 2], blocks[blocks.length - 1]];
      if (prev.sum / prev.size <= last.sum / last.size) break;
      prev.sum += last.sum; prev.size += last.size; blocks.pop();
    }
  });
  const placed: number[] = [];
  for (const b of blocks) {
    const mean = Math.min(top, Math.max(low, b.sum / b.size));
    for (let i = 0; i < b.size; i += 1) placed.push(mean + placed.length * gap);
  }
  return placed;
}

export function computeRoutingLayout({ width, columns, links }: RoutingLayoutInput): RoutingLayout {
  const { cardHeight, pitch, planeHeight, columnX } = routingMetrics(width);
  const centre = planeHeight / 2;
  const [low, high, minBend] = [PAD_Y + cardHeight / 2, planeHeight - PAD_Y - cardHeight / 2, MIN_BEND_ROWS * pitch];
  const y = new Map<string, number>();
  columns.model.forEach((id, i) => y.set(id, centre + (i - (columns.model.length - 1) / 2) * pitch));

  const linked = new Map<string, number[]>();
  for (const [from, to] of links) {
    const model = y.has(from) ? from : y.has(to) ? to : undefined;
    const other = model === from ? to : from;
    if (model === undefined || other === model) continue;
    const list = linked.get(other);
    if (list) list.push(y.get(model)!); else linked.set(other, [y.get(model)!]);
  }

  const place = (ids: readonly string[], fan: number, lean: number, quietSide: 1 | -1) => {
    const anchors = ids.map((id, i) => {
      const ys = linked.get(id);
      return ys?.length ? ys.reduce((s, v) => s + v, 0) / ys.length : centre + (i - (ids.length - 1) / 2) * pitch;
    });
    const desired = ids.map((_, i) => {
      const anchor = anchors[i];
      const group = anchors.map((o, oi) => [o, oi] as const).filter(([o]) => Math.abs(o - anchor) < 0.5);
      const rank = group.findIndex(([, oi]) => oi === i);
      const offset = anchor - centre;
      const side = Math.abs(offset) > 0.5 ? Math.sign(offset) : quietSide;
      return centre + offset * fan + (rank - (group.length - 1) / 2) * pitch + (group.length % 2 === 1 ? side * lean * pitch : 0);
    });
    const closest = (i: number, v: number) => (linked.get(ids[i]) ?? []).reduce((b, my) => (Math.abs(my - v) < Math.abs(b - v) ? my : b), Infinity);

    let placed = spreadColumn(desired, pitch, low, high);
    for (let pass = 0; pass < 6; pass += 1) {
      let straight = false;
      placed.forEach((v, i) => {
        const nearest = closest(i, v);
        if (!Number.isFinite(nearest) || Math.abs(nearest - v) >= minBend - 0.5) return;
        straight = true;
        const roomAbove = i === 0 ? v - low : v - placed[i - 1] - pitch;
        const roomBelow = i === placed.length - 1 ? high - v : placed[i + 1] - v - pitch;
        const leaning = Math.abs(v - nearest) > 0.5 ? Math.sign(v - nearest) : Math.sign(desired[i] - nearest) || quietSide;
        const roomOf = (dir: number) => (dir < 0 ? roomAbove : roomBelow);
        desired[i] = nearest + (roomOf(leaning) >= minBend || roomOf(leaning) >= roomOf(-leaning) ? leaning : -leaning) * minBend * 1.3;
      });
      if (!straight) break;
      placed = spreadColumn(desired, pitch, low, high);
    }

    const leastBend = (vals: number[]) => vals.reduce((m, v, i) => Math.min(m, Math.abs(closest(i, v) - v)), Infinity);
    if (leastBend(placed) < minBend - 0.5) {
      let best = placed;
      for (let step = 1; step <= 12; step += 1) {
        for (const dir of [quietSide, -quietSide]) {
          const shift = (dir * step * pitch) / 12;
          if (placed[0] + shift < low - 0.5 || placed[placed.length - 1] + shift > high + 0.5) continue;
          const shifted = placed.map((v) => v + shift);
          if (leastBend(shifted) > leastBend(best) + 0.5) best = shifted;
        }
      }
      placed = best;
    }
    ids.forEach((id, i) => y.set(id, placed[i]));
  };

  place(columns.client, CLIENT_FAN, CLIENT_LEAN, -1);
  place(columns.target, TARGET_FAN, TARGET_LEAN, 1);

  const layout: RoutingLayout = new Map();
  for (const col of ['client', 'model', 'target'] as const) {
    for (const id of columns[col]) layout.set(id, { x: Math.round(columnX[col]), y: Math.round((y.get(id) ?? centre) - cardHeight / 2) });
  }
  return layout;
}

interface Point { x: number; y: number }
export function linkCurve(from: Point, to: Point): string {
  const dx = (to.x - from.x) * 0.5;
  return `M ${from.x.toFixed(1)} ${from.y.toFixed(1)} C ${(from.x + dx).toFixed(1)} ${from.y.toFixed(1)}, ${(to.x - dx).toFixed(1)} ${to.y.toFixed(1)}, ${to.x.toFixed(1)} ${to.y.toFixed(1)}`;
}
export const laneBetween = (from: Point, to: Point, m: RoutingMetrics): string =>
  linkCurve({ x: from.x + m.cardWidth, y: from.y + m.cardHeight / 2 }, { x: to.x, y: to.y + m.cardHeight / 2 });

export function easingOf(easing: string): (progress: number) => number {
  const values = easing.match(/-?\d*\.?\d+/g)?.map(Number);
  if (!values || values.length !== 4) return (p) => p;
  const [x1, y1, x2, y2] = values;
  const at = (a: number, b: number, t: number) => 3 * a * t * (1 - t) ** 2 + 3 * b * t ** 2 * (1 - t) + t ** 3;
  return (progress) => {
    if (progress <= 0) return 0;
    if (progress >= 1) return 1;
    let [lo, hi, t] = [0, 1, progress];
    for (let s = 0; s < 20; s += 1) { t = (lo + hi) / 2; if (at(x1, x2, t) < progress) lo = t; else hi = t; }
    return at(y1, y2, t);
  };
}
